//! A function's bytecode to the structurer's instructions, and each expression in it to loom's
//! syntax.

use std::cell::Cell;
use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};

use loom_cooked::{Conversion, Expr as Cooked};

use super::code::{Code, Insn};
use super::flow::RunStack;
use super::input::{field_name, from_script, object_name, split_function, Prop, PropTy};
use super::program::{invented, own_name, short, Blueprint, Callee, Dir, Program};
use crate::builtins;
use crate::syntax::{BinaryOp, Expr, ExprKind, Span, UnaryOp};

/// What one bytecode statement does, before the structurer puts it in place.
#[derive(Debug, Clone, PartialEq)]
pub enum Lx {
    /// `target = value`. `pure` when the value only computes, so reading it again later gives
    /// the same.
    Assign { target: Expr, value: Expr, pure: bool },
    /// `let name = call`, for a call with several outputs, which are read as its members.
    Record { name: String, call: Expr },
    /// A call on its own.
    Do(Expr),
    /// A delegate variable set to one of an object's functions, for a later `Delegate`.
    Bind { var: String, object: Expr, function: String },
    /// A delegate variable added to a dispatcher, or removed from it, as `method`, `bind` or
    /// `unbind`, says.
    Delegate { dispatcher: Expr, var: String, method: &'static str },
    /// A comment on the statements after it, saying what the lift filled in.
    Comment(String),
}

pub type Stmts = Vec<Lx>;

/// The array of ints a function keeps its flow stack in where the bytecode's grows without end:
/// each is the offset a pop goes on at.
pub struct FlowStack {
    pub name: String,
    /// Whether the code uses it.
    pub used: Cell<bool>,
}

impl FlowStack {
    fn array(&self) -> Expr {
        self.used.set(true);
        e(ExprKind::Name(self.name.clone()))
    }

    fn last(&self) -> Expr {
        e(ExprKind::Method(Box::new(self.array()), "LastIndex".into(), Vec::new()))
    }
}

impl RunStack<Stmts, Expr> for FlowStack {
    fn start(&self, places: &[usize]) -> Stmts {
        let items = places.iter().map(|&place| e(ExprKind::Int(place as i64))).collect();
        vec![
            Lx::Comment(format!("{} keeps the original's flow stack, which grows on every pass, and where each of its jumps goes: each is an offset in the original, the last where it goes on at next", self.name)),
            Lx::Assign { target: self.array(), value: e(ExprKind::ArrayLiteral(items)), pure: false },
        ]
    }

    fn push(&self, place: usize) -> Stmts {
        vec![Lx::Do(e(ExprKind::Method(Box::new(self.array()), "Add".into(), vec![e(ExprKind::Int(place as i64))])))]
    }

    fn pop(&self) -> Stmts {
        vec![Lx::Do(e(ExprKind::Method(Box::new(self.array()), "Remove".into(), vec![self.last()])))]
    }

    fn is_empty(&self) -> Expr {
        e(ExprKind::Method(Box::new(self.array()), "IsEmpty".into(), Vec::new()))
    }

    fn top_is(&self, place: usize) -> Expr {
        let top = e(ExprKind::Index(Box::new(self.array()), Box::new(self.last())));
        e(ExprKind::Binary(BinaryOp::Eq, Box::new(top), Box::new(e(ExprKind::Int(place as i64)))))
    }
}

/// One function's bytecode being read: the Blueprint it belongs to, and its locals.
pub struct Reader<'p, 'a> {
    pub program: &'p Program<'a>,
    pub bp: &'p Blueprint,
    /// The function's parameters and locals, by cooked name.
    pub locals: HashMap<String, Prop>,
    /// Names given to locals, by cooked name: a parameter's, or an event's parameter for the
    /// event graph's copy of it.
    pub names: HashMap<String, String>,
    /// Names the code is read under that are not its own locals, such as the parameters of the
    /// events the event graph runs, which its copies of them are renamed to.
    params_elsewhere: HashSet<String>,
    /// Locals set by a call's out argument, which must be declared as variables.
    pub out_args: HashSet<String>,
    /// Locals passed to a parameter taken by reference, which must stay variables.
    pub by_ref: HashSet<String>,
    /// A function library's function has no self.
    pub library: bool,
    /// The names given the records of calls' outputs, which the lift makes up.
    pub records: HashSet<String>,
    /// Locals set to a byte written out through Make Literal Byte, as loom's build writes an
    /// enum's value, by cooked name, with the byte.
    literal_bytes: HashMap<String, Cooked>,
    /// The enums a plain byte was made a value of, as `E_Tool(n)`, by name.
    pub enum_calls: HashSet<String>,
    /// Whether the code calls anything that isn't pure, which the compiler refuses in a
    /// `pure fn`.
    pub calls_impure: bool,
    /// Locals set to what load() loaded, by cooked name, with the class its reference promises,
    /// which load() casts what it loads back to.
    loads: HashMap<String, String>,
    /// Every name the function's code may use, so a name the lifter makes up takes none of them.
    taken: HashSet<String>,
    /// What the lift filled in for the statement being read, written as comments above it.
    notes: Vec<String>,
    /// Actors a Spawn Actor from Class node has begun spawning and not yet finished, by the
    /// cooked name of the local that holds each, with the spawn() it is read back as and the
    /// class it spawns.
    spawning: HashMap<String, (Expr, String)>,
}

fn e(kind: ExprKind) -> Expr {
    Expr { kind, span: Span::default() }
}

fn name(n: &str) -> Expr {
    e(ExprKind::Name(n.to_string()))
}

impl<'p, 'a> Reader<'p, 'a> {
    pub fn new(program: &'p Program<'a>, bp: &'p Blueprint, function: &loom_cooked::Function) -> Result<Self> {
        let mut locals = HashMap::new();
        for p in &function.properties {
            let prop = Prop::of(p)?;
            locals.insert(prop.name.clone(), prop);
        }
        let library = program.is_subclass(&bp.class, "/Script/Engine.BlueprintFunctionLibrary");
        // The Blueprint's own names, which a local must not take.
        let mut taken: HashSet<String> = bp.functions.values().map(|f| f.name.clone()).collect();
        taken.extend(bp.source.properties.iter().map(|p| p.name.clone()));
        let mut cooked: Vec<&String> = locals.keys().collect();
        cooked.sort();
        let mut names = HashMap::new();
        // Parameters keep their names; the compiler's locals are named for what they hold.
        for c in cooked.iter().filter(|c| locals[**c].is_param()) {
            let n = own_name(c)?;
            taken.insert(n.clone());
            names.insert((*c).clone(), n);
        }
        // A user's local keeps its own name, which a compiler's local named for what it holds
        // might otherwise take first.
        let (users, compilers): (Vec<&&String>, Vec<&&String>) = cooked.iter().filter(|c| !locals[**c].is_param()).partition(|c| readable(c) == ***c);
        for c in users.into_iter().chain(compilers) {
            // Where loom's build holds an out parameter while the function runs, it is the
            // parameter.
            if let Some(param) = super::loom_built::out_holder(c).filter(|p| locals.get(*p).is_some_and(Prop::is_param)) {
                names.insert((*c).clone(), names[param].clone());
                continue;
            }
            let n = fresh(&mut taken, &readable(c));
            names.insert((*c).clone(), n);
        }
        // A user's local keeps its name, which must be one a source can write.
        for n in names.values() {
            own_name(n)?;
        }
        Ok(Reader { program, bp, locals, names, params_elsewhere: HashSet::new(), out_args: HashSet::new(), by_ref: HashSet::new(), library, taken, records: HashSet::new(), literal_bytes: HashMap::new(), enum_calls: HashSet::new(), calls_impure: false, loads: HashMap::new(), notes: Vec::new(), spawning: HashMap::new() })
    }

    /// Reads the code as the body of functions that have these parameters too, as the event graph
    /// is read as each event's handler, its copy of each parameter renamed to the parameter.
    pub fn params_elsewhere(&mut self, params: impl IntoIterator<Item = String>) {
        self.params_elsewhere.extend(params);
    }

    /// Gives a name to a local that is not the compiler's, such as a waiting handler's, by giving
    /// any of the compiler's locals that has it a name of its own.
    pub fn make_room(&mut self, name: &str) {
        let holders: Vec<String> = self.names.iter().filter(|(c, n)| *n == name && !self.locals.get(*c).is_some_and(Prop::is_param)).map(|(c, _)| c.clone()).collect();
        self.taken.insert(name.to_string());
        for c in holders {
            let other = fresh(&mut self.taken, name);
            self.names.insert(c, other);
        }
    }

    /// The array a flow stack that grows without end is kept in, under a name the code does not
    /// use. It is one of the locals only once the code uses it, with `keep_flow_stack`.
    pub fn flow_stack(&mut self) -> FlowStack {
        FlowStack { name: fresh(&mut self.taken, "flowStack"), used: Cell::new(false) }
    }

    /// Makes the flow stack's array one of the locals, if the code uses it.
    pub fn keep_flow_stack(&mut self, stack: &FlowStack) {
        if stack.used.get() {
            let prop = Prop { name: stack.name.clone(), ty: PropTy::Array(Box::new(PropTy::Int)), param: None, editable: false, exposed: false, read_only: false, transient: false };
            self.locals.insert(stack.name.clone(), prop);
            self.names.insert(stack.name.clone(), stack.name.clone());
        }
    }

    /// The function's bytecode as instructions.
    pub fn code(&mut self, function: &loom_cooked::Function) -> Result<Code<Stmts, Expr>> {
        let mut insns: Vec<(usize, Insn<Stmts, Expr>)> = Vec::new();
        // A node that makes an object with a pin for each property its class exposes on spawn,
        // whose sets by name of the object follow its call: the local it set, the class, and
        // the instruction that sets the local.
        let mut making: Option<(String, String, usize)> = None;
        let statements = super::loom_built::message_calls(function.bytecode.as_deref().unwrap_or_default());
        for s in &statements {
            let at = s.at as usize;
            if let Some((local, class, index)) = making.clone() {
                let set = by_name_set(&s.expr).filter(|(_, o, ..)| matches!(o, Cooked::Local { variable } if variable.name == local));
                // A set of a variable the class does not expose on spawn, as a node keeps from
                // before its pin's variable stopped being exposed, has no pin to give it: it is
                // the set it compiles to, made on the new object after the call.
                let unexposed = match set {
                    Some((_, _, field, _)) => self.program.exposed_on_spawn(&class, field)? == Some(false),
                    None => false,
                };
                if let Some((_, _, field, value)) = set.filter(|_| !unexposed) {
                    // A pin left at its default, whose value the compiler keeps in a local of its
                    // own that nothing sets: the node is given nothing for it, as it was.
                    if matches!(value, Cooked::Local { variable } if variable.name.starts_with("Temp_") && !sets_local(&statements, &variable.name)) {
                        insns.push((at, Insn::Nothing));
                        continue;
                    }
                    let named = self.named_value(&class, field, value).with_context(|| format!("at offset {at}"))?;
                    let Insn::Stmt(made) = &mut insns[index].1 else { unreachable!("a node's call is a statement") };
                    let Some(Lx::Assign { value: call, .. }) = made.iter_mut().rev().find(|l| matches!(l, Lx::Assign { .. })) else {
                        unexpected!("at offset {at}: a property set by name on what a node made, where the node's value is not set");
                    };
                    give_by_name(call, named)?;
                    insns.push((at, Insn::Nothing));
                    continue;
                }
                // The sets may be fed by pure nodes, which compute into the compiler's locals
                // between them. Anything else ends the node's sets.
                let feeds = matches!(&s.expr, Cooked::Let { variable, value } if matches!(variable.as_ref(), Cooked::Local { variable } if variable.name != local) && self.is_pure(value));
                if !feeds && !unexposed {
                    making = None;
                }
            }
            let starts = self.makes_with_spawn_pins(&s.expr);
            let insn = self.statement(&s.expr).with_context(|| format!("at offset {at}"))?;
            insns.push((at, insn));
            if let Some((local, class)) = starts {
                making = Some((local, class, insns.len() - 1));
            }
        }
        Ok(Code { insns })
    }

    /// The name a local is written as.
    pub fn local_name(&self, cooked: &str) -> String {
        self.names.get(cooked).cloned().unwrap_or_else(|| cooked.to_string())
    }

    fn statement(&mut self, s: &Cooked) -> Result<Insn<Stmts, Expr>> {
        Ok(match s {
            Cooked::Jump { to } => Insn::Jump(*to as usize),
            Cooked::JumpIfNot { condition, to } => Insn::JumpIfNot(self.expr(condition)?, *to as usize),
            Cooked::PushExecutionFlow { to } => Insn::Push(*to as usize),
            Cooked::PopExecutionFlow => Insn::Pop,
            Cooked::PopExecutionFlowIfNot { condition } => Insn::PopIfNot(self.expr(condition)?),
            Cooked::ComputedJump { .. } => Insn::ComputedJump,
            Cooked::Return => Insn::Return,
            Cooked::EndOfScript => Insn::End,
            // Nothing, or a breakpoint's or a wire's marker the editor's compile leaves.
            Cooked::Nothing => Insn::Nothing,
            _ => {
                let mut out = Vec::new();
                let resume = self.effect(s, &mut out)?;
                let notes = std::mem::take(&mut self.notes);
                out.splice(0..0, notes.into_iter().map(Lx::Comment));
                match resume {
                    Some(resume) => Insn::Latent { call: out, resume },
                    None => Insn::Stmt(out),
                }
            }
        })
        .and_then(|insn| match self.notes.is_empty() {
            true => Ok(insn),
            false => not_yet!("{} in {}, which has no statement of its own to say so above", self.notes.join("; "), token(s)),
        })
    }

    /// Notes that the cooked call left out the parameters after `given`, which the engine runs
    /// with each at its zero, as a call in the source must give them.
    fn left_out(&mut self, function: &str, missing: &[String]) {
        let names = missing.join(", ");
        self.notes.push(format!("the cooked call of {function} left out {names}, which the engine gives its zero, so the zero is written here"));
    }

    /// A statement that does something. Returns the offset a latent call resumes at.
    fn effect(&mut self, s: &Cooked, out: &mut Stmts) -> Result<Option<usize>> {
        if self.sets_on_spawn(s)? {
            return Ok(None);
        }
        match s {
            Cooked::Let { variable, value } => {
                if let Cooked::Local { variable: local } = variable.as_ref() {
                    if self.begins_spawn(&local.name, value)? {
                        return Ok(None);
                    }
                }
                let target = self.place(variable)?;
                if let (Cooked::Local { variable: local }, Some(byte)) = (variable.as_ref(), literal_byte(value)) {
                    self.literal_bytes.insert(local.name.clone(), byte.clone());
                }
                if let (Cooked::Local { variable: local }, Some(class)) = (variable.as_ref(), self.loaded_class(value)) {
                    self.loads.insert(local.name.clone(), class);
                }
                // An enum variable is set to a byte, which is one of its values.
                let ty = self.enum_of(variable).map(PropTy::Enum).or_else(|| holds_map_const(value).then(|| self.place_ty(variable)).flatten());
                self.assign(target, value, ty.as_ref(), out)?;
            }
            Cooked::LetOnPersistentFrame { variable, value } => {
                let target = name(&self.local_name(&variable.name));
                self.assign(target, value, None, out)?;
            }
            Cooked::SetArray { array, items } => {
                let target = self.place(array)?;
                if holds_map_const(array) || items.iter().any(holds_map_const) {
                    let item = match self.place_ty(array) {
                        Some(PropTy::Array(item)) => Some(*item),
                        _ => None,
                    };
                    return self.fill_array(target, items, item.as_ref(), out).map(|_| None);
                }
                let item = match self.place_ty(array) {
                    Some(PropTy::Array(item)) => Some(*item),
                    _ => None,
                };
                self.set_items(target, items, item.as_ref(), out)?;
            }
            Cooked::SetSet { set, items } => {
                let target = self.place(set)?;
                let item = match self.place_ty(set) {
                    Some(PropTy::Set(item)) => Some(*item),
                    _ => None,
                };
                self.set_items(target, items, item.as_ref(), out)?;
            }
            Cooked::SetMap { map, entries } => {
                // A map literal is only a variable's default in loom, so the map is emptied and
                // filled an entry at a time.
                let target = self.place(map)?;
                out.push(Lx::Do(e(ExprKind::Method(Box::new(target.clone()), "Clear".into(), Vec::new()))));
                for (key, value) in entries {
                    let key = self.expr(key)?;
                    let value = self.expr(value)?;
                    out.push(Lx::Assign { target: e(ExprKind::Index(Box::new(target.clone()), Box::new(key))), value, pure: false });
                }
            }
            Cooked::BindDelegate { delegate, object, function } => {
                let var = self.local_var(delegate)?;
                // The function is the object's class's, written as that class spells it.
                let class = self.class_of(object).unwrap_or_else(|| self.bp.class.clone());
                let object = self.expr(object)?;
                let function = match self.program.function(&class, function) {
                    Some((_, Callee::Lifted(f))) => f.name,
                    _ => function.clone(),
                };
                out.push(Lx::Bind { var, object, function });
            }
            Cooked::AddMulticastDelegate { dispatcher, delegate } => {
                let dispatcher = self.expr(dispatcher)?;
                let var = self.local_var(delegate)?;
                out.push(Lx::Delegate { dispatcher, var, method: "bind" });
            }
            Cooked::RemoveMulticastDelegate { dispatcher, delegate } => {
                let dispatcher = self.expr(dispatcher)?;
                let var = self.local_var(delegate)?;
                out.push(Lx::Delegate { dispatcher, var, method: "unbind" });
            }
            Cooked::ClearMulticastDelegate { dispatcher } => {
                let dispatcher = self.expr(dispatcher)?;
                out.push(Lx::Do(e(ExprKind::Method(Box::new(dispatcher), "unbind_all".into(), Vec::new()))));
            }
            Cooked::CallMulticastDelegate { signature, dispatcher, args } => {
                let dispatcher = self.expr(dispatcher)?;
                // Each argument is written for its parameter's type where the signature is a
                // Blueprint's, such as a byte that is an enum's value.
                let params = self.signature_params(signature)?;
                let mut values = Vec::new();
                for (i, a) in args.iter().enumerate() {
                    values.push(self.arg(a, params.get(i))?);
                }
                self.calls_impure = true;
                out.push(Lx::Do(e(ExprKind::Method(Box::new(dispatcher), "broadcast".into(), values))));
            }
            _ => {
                if let Some((function, object, property, value)) = by_name_set(s) {
                    if self.set_by_name(function, object, property, value, out)? {
                        return Ok(None);
                    }
                }
                return self.call_statement(s, None, out);
            }
        }
        Ok(None)
    }

    /// A call of one of the engine's Set<Type>PropertyByName functions, which only a call
    /// function node placed outside the palette makes, as the palette hides them. Where the
    /// object's class has the property and code may set it, the call sets it as a Set node does,
    /// which is how loom builds it. Anywhere else it stays the call it is, and false is returned.
    fn set_by_name(&mut self, _function: &str, object: &Cooked, property: &str, value: &Cooked, out: &mut Stmts) -> Result<bool> {
        let Some(class) = self.class_of(object) else {
            return Ok(false);
        };
        let Ok(ty) = self.settable(&class, property)? else {
            return Ok(false);
        };
        let target = e(ExprKind::Member(Box::new(self.expr(object)?), property.to_string()));
        let value = self.arg(value, Some(&ty))?;
        self.calls_impure = true;
        out.push(Lx::Assign { target, value, pure: false });
        Ok(true)
    }

    /// The type of a property a class has that code may set, or why it may not.
    fn settable(&self, class: &str, property: &str) -> Result<Result<PropTy, String>> {
        let mut class = class.to_string();
        while let Some(bp) = self.program.blueprint(&class) {
            if let Some(p) = bp.source.properties.iter().find(|p| p.name == property) {
                return Ok(Ok(PropTy::of(&p.ty)?));
            }
            class = bp.parent.clone();
        }
        Ok(match self.program.db.property(&class, property) {
            Some(p) if p.read_only => Err(format!("{} makes read-only", self.program.class_name(&class)?)),
            Some(p) => Ok(PropTy::from_ty(&p.ty)?),
            None => Err(format!("{} does not have", self.program.class_name(&class)?)),
        })
    }

    /// The types of a dispatcher's parameters, in order, from its signature where one of the
    /// input's Blueprints declares it, else none.
    fn signature_params(&self, signature: &str) -> Result<Vec<PropTy>> {
        let (class, function) = split_function(signature)?;
        let Some(f) = self.program.blueprint(class).and_then(|bp| super::blueprint::source_function(&bp.source, function)) else {
            return Ok(Vec::new());
        };
        let mut params = Vec::new();
        for p in &f.properties {
            let p = Prop::of(p)?;
            if p.is_param() {
                params.push(p.ty);
            }
        }
        Ok(params)
    }

    /// An array or a set set to its items.
    fn set_items(&mut self, target: Expr, items: &[Cooked], item: Option<&PropTy>, out: &mut Stmts) -> Result<()> {
        // Each item is written as the container's item type says, as an enum's value for a byte.
        let mut values = Vec::new();
        for i in items {
            values.push(self.arg(i, item)?);
        }
        let value = if values.is_empty() { e(ExprKind::EmptyArray) } else { e(ExprKind::ArrayLiteral(values)) };
        out.push(Lx::Assign { target, value, pure: false });
        Ok(())
    }

    /// `target = value`, where the value may be a call whose outputs go to other variables too.
    /// `ty` is the target's type, where the value is written by it.
    fn assign(&mut self, target: Expr, value: &Cooked, ty: Option<&PropTy>, out: &mut Stmts) -> Result<()> {
        if holds_map_const(value) {
            return self.fill(target, value, ty, out);
        }
        if is_call(value) {
            let call = self.call(value, None)?;
            return self.finish_call(call, Some(target), out).map(|_| ());
        }
        let v = self.arg(value, ty)?;
        let pure = self.is_pure(value);
        out.push(Lx::Assign { target, value: v, pure });
        Ok(())
    }

    /// The type of a variable or field the bytecode sets, where it can be told.
    fn place_ty(&self, v: &Cooked) -> Option<PropTy> {
        match v {
            Cooked::Local { variable } | Cooked::LocalOut { variable } | Cooked::Instance { variable } | Cooked::Default { variable } | Cooked::StructMember { variable, .. } => self.program.variable_ty(variable).ok(),
            Cooked::Context { member, .. } => self.place_ty(member),
            _ => None,
        }
    }

    /// Sets a variable to a constant that holds a map, statement by statement, since loom writes
    /// a map literal only as a variable's default. `ty` is the variable's type, where it is known,
    /// which keys and values are written by, such as an enum's.
    fn fill(&mut self, target: Expr, value: &Cooked, ty: Option<&PropTy>, out: &mut Stmts) -> Result<()> {
        match value {
            Cooked::MapConst { entries } => {
                let (key_ty, value_ty) = match ty {
                    Some(PropTy::Map(k, v)) => (Some(k.as_ref()), Some(v.as_ref())),
                    _ => (None, None),
                };
                out.push(Lx::Do(e(ExprKind::Method(Box::new(target.clone()), "Clear".into(), Vec::new()))));
                for (key, v) in entries {
                    let key = self.arg(key, key_ty)?;
                    self.fill(e(ExprKind::Index(Box::new(target.clone()), Box::new(key))), v, value_ty, out)?;
                }
                Ok(())
            }
            Cooked::StructConst { structure, fields: values } if holds_map_const(value) => {
                let fields = self.program.struct_fields(structure)?;
                if fields.len() != values.len() {
                    unexpected!("a {} constant with {} values for {} fields", short(structure), values.len(), fields.len());
                }
                // The struct's plain fields at once, then each field that holds a map.
                let mut made = Vec::new();
                let mut later = Vec::new();
                for ((n, ty), v) in fields.iter().zip(values) {
                    if holds_map_const(v) {
                        later.push((n.clone(), ty, v));
                    } else {
                        made.push((n.clone(), self.arg(v, Some(ty))?));
                    }
                }
                out.push(Lx::Assign { target: target.clone(), value: e(ExprKind::Make(self.program.struct_name(structure)?, made)), pure: false });
                for (n, ty, v) in later {
                    self.fill(e(ExprKind::Member(Box::new(target.clone()), n)), v, Some(ty), out)?;
                }
                Ok(())
            }
            Cooked::ArrayConst { items } if holds_map_const(value) => {
                let item = match ty {
                    Some(PropTy::Array(item)) => Some(item.as_ref()),
                    _ => None,
                };
                self.fill_array(target, items, item, out)
            }
            _ => {
                let v = self.arg(value, ty)?;
                out.push(Lx::Assign { target, value: v, pure: false });
                Ok(())
            }
        }
    }

    /// An array sized to its items, then each item set in place.
    fn fill_array(&mut self, target: Expr, items: &[Cooked], item: Option<&PropTy>, out: &mut Stmts) -> Result<()> {
        out.push(Lx::Assign { target: target.clone(), value: e(ExprKind::EmptyArray), pure: false });
        let size = e(ExprKind::Int(items.len() as i64));
        out.push(Lx::Do(e(ExprKind::Method(Box::new(target.clone()), "Resize".into(), vec![size]))));
        for (i, value) in items.iter().enumerate() {
            let at = e(ExprKind::Index(Box::new(target.clone()), Box::new(e(ExprKind::Int(i as i64)))));
            self.fill(at, value, item, out)?;
        }
        Ok(())
    }

    fn call_statement(&mut self, s: &Cooked, target: Option<Expr>, out: &mut Stmts) -> Result<Option<usize>> {
        if !is_call(s) {
            not_yet!("{} as a statement", token(s));
        }
        let call = self.call(s, None)?;
        self.finish_call(call, target, out)
    }

    /// Puts a call in place: on its own, or assigned, with its outputs read from a record.
    fn finish_call(&mut self, call: Call, target: Option<Expr>, out: &mut Stmts) -> Result<Option<usize>> {
        let Call { expr, outputs, value_to, reads, returns, pure, resume } = call;
        let target = match (target, value_to) {
            (Some(_), Some(_)) => unexpected!("a call whose value goes to two variables"),
            (t, v) => t.or(v),
        };
        if outputs.is_empty() {
            match target {
                Some(t) => out.push(Lx::Assign { target: t, value: expr, pure }),
                // A call that only computes does nothing on its own, and loom refuses one there.
                None if pure => {}
                None => out.push(Lx::Do(expr)),
            }
        } else {
            // A call's outputs are named for the call, as its return value is.
            let record = fresh(&mut self.taken, &lower_first(&invented(&call_name(&expr))));
            self.records.insert(record.clone());
            out.push(Lx::Record { name: record.clone(), call: expr });
            let member = |m: &str| e(ExprKind::Member(Box::new(name(&record)), m.to_string()));
            if let Some(t) = target {
                if !returns {
                    unexpected!("a call with no return value assigned to a variable");
                }
                out.push(Lx::Assign { target: t, value: member("ReturnValue"), pure: true });
            }
            for (target, output) in outputs {
                out.push(Lx::Assign { target, value: member(&output), pure: true });
            }
        }
        for (target, value) in reads {
            out.push(Lx::Assign { target, value, pure: true });
        }
        Ok(resume)
    }

    /// A variable an assignment or an out argument writes.
    /// Where a value is put. A field the project's types make read-only has no pin on any node
    /// that could set it, though the project the mod was built in let it be set.
    fn place(&mut self, v: &Cooked) -> Result<Expr> {
        if let Cooked::StructMember { variable, .. } = v {
            if from_script(&variable.owner) {
                let path = &variable.owner;
                let spelled = self.program.field_spelling(path, &variable.name);
                if self.program.db.field_read_only(path, &spelled) {
                    missing!("{}'s {spelled} set, which the project's types make read-only", short(path));
                }
            }
        }
        self.expr(v)
    }

    fn local_var(&mut self, v: &Cooked) -> Result<String> {
        match v {
            // Named as reading the local names it, so a read of the delegate finds what it binds.
            Cooked::Local { variable } | Cooked::LocalOut { variable } => Ok(self.local_name(&variable.name)),
            other => not_yet!("a delegate held in {:?}", Some(token(other))),
        }
    }

    /// Whether an expression only computes a value.
    pub fn is_pure(&self, v: &Cooked) -> bool {
        match v {
            Cooked::Call { .. } | Cooked::VirtualCall { .. } => self.callee(v, None).map(|(_, c)| callee_pure(&c)).unwrap_or(false),
            Cooked::Context { object, member, .. } => {
                if is_call(member) {
                    let class = self.class_of(object);
                    self.callee(member, class.as_deref()).map(|(_, c)| callee_pure(&c)).unwrap_or(false)
                } else {
                    true
                }
            }
            Cooked::DynamicCast { .. } | Cooked::MetaCast { .. } => false,
            _ => true,
        }
    }

    /// The function a call reaches, and the class it is looked up on.
    fn callee(&self, v: &Cooked, on: Option<&str>) -> Result<(String, Callee)> {
        // A final call names the class that declares the function; a call through an object
        // looks it up on the object's class.
        let (lookup, function) = match v {
            Cooked::Call { function, .. } => {
                let (class, function) = split_function(function)?;
                (class.to_string(), function.to_string())
            }
            Cooked::VirtualCall { function, .. } => (on.map_or_else(|| self.bp.class.clone(), str::to_string), function.clone()),
            other => unexpected!("{} where a call should be", token(other)),
        };
        if let Some(found) = self.program.function(&lookup, &function) {
            return Ok(found);
        }
        // A class the project's types lack says so, rather than that its function is unknown.
        self.program.class_name(&lookup)?;
        missing!("{}.{function}, which the project's types do not have", short(&lookup))
    }

    /// The class of the object an expression gives, where it can be told.
    fn class_of(&self, v: &Cooked) -> Option<String> {
        match v {
            Cooked::SelfObject => Some(self.bp.class.clone()),
            Cooked::Local { variable } | Cooked::LocalOut { variable } | Cooked::Instance { variable } | Cooked::Default { variable } | Cooked::StructMember { variable, .. } => {
                match self.program.variable_ty(variable).ok()? {
                    PropTy::Object(c) | PropTy::Interface(c) => Some(c),
                    _ => None,
                }
            }
            Cooked::Object { path } => {
                // A class default object, Default__X, stands for its class.
                let (package, object) = path.rsplit_once('.')?;
                let class = object.strip_prefix("Default__")?;
                Some(format!("{package}.{class}"))
            }
            Cooked::Context { member, .. } => self.class_of(member),
            Cooked::DynamicCast { class, .. } => Some(class.clone()),
            Cooked::InterfaceContext { value } => self.class_of(value),
            _ => None,
        }
    }

    /// The object, cast to `owner` where the bytecode reaches a member of `owner`, a subclass of
    /// the object's class `on`, through it. The VM takes the object as the subclass without
    /// checking, and a source says so with a cast.
    fn downcast(&self, object: Expr, on: Option<&str>, owner: &str) -> Result<Expr> {
        match on {
            Some(on) if !self.program.is_subclass(on, owner) && self.program.is_subclass(owner, on) => {
                let class = name(&self.program.class_value(owner)?);
                Ok(e(ExprKind::Call("cast".into(), vec![object, class], false)))
            }
            _ => Ok(object),
        }
    }

    /// A call: its expression, and the variables that receive its out arguments. `object` is
    /// the expression the call is made through, when it is.
    fn call(&mut self, v: &Cooked, object: Option<&Cooked>) -> Result<Call> {
        let call = self.call_of(v, object)?;
        self.calls_impure |= !call.pure && !changes_only_a_local(v);
        Ok(call)
    }

    /// Whether a statement setting `local` to `value` begins a Spawn Actor from Class node's
    /// spawn, which is then held until the call that finishes it, where it is read as spawn().
    fn begins_spawn(&mut self, local: &str, value: &Cooked) -> Result<bool> {
        let Cooked::Call { function, args } = value else { return Ok(false) };
        if function != crate::nodes::SPAWN_BEGIN {
            return Ok(false);
        }
        let Some(Cooked::Object { path: class }) = args.get(1) else {
            not_yet!("spawning an actor of a class chosen as it runs");
        };
        let call = self.call(value, None)?;
        self.spawning.insert(local.to_string(), (call.expr, class.clone()));
        Ok(true)
    }

    /// Whether this Blueprint overrides the function a call names, which `owner`, a class it
    /// derives from, declares.
    fn overrides(&self, owner: &str, v: &Cooked) -> Result<bool> {
        let function = call_function_name(v)?;
        Ok(self.program.is_subclass(&self.bp.class, owner) && self.bp.functions.contains_key(&function))
    }

    /// Whether a statement sets, by name, a property of an actor begun spawning, as a Spawn Actor
    /// from Class node does for each pin of a property its class exposes on spawn. The value is
    /// given to the spawn() by the property's name.
    fn sets_on_spawn(&mut self, s: &Cooked) -> Result<bool> {
        let Some((_, Cooked::Local { variable }, field, value)) = by_name_set(s) else { return Ok(false) };
        let Some((_, class)) = self.spawning.get(&variable.name) else { return Ok(false) };
        let class = class.clone();
        let named = self.named_value(&class, field, value)?;
        let (spawn, _) = self.spawning.get_mut(&variable.name).expect("a spawn begun");
        give_by_name(spawn, named)?;
        Ok(true)
    }

    /// A value a node's pin for a property its class exposes on spawn is given, by the
    /// property's name, as a built-in takes it.
    fn named_value(&mut self, class: &str, field: &str, value: &Cooked) -> Result<Expr> {
        let ty = self.program.settable_property(class, field)?.ok_or_else(|| refusal!(Unexpected, "{field} set on a new {}, which its class does not have", short(class)))?;
        // An enum's pin is given its value as a byte, as a Make Literal Byte of it.
        let value = match (&ty, self.byte_of(value)) {
            (PropTy::Enum(_), Some(byte)) => byte.clone(),
            _ => value.clone(),
        };
        let value = self.arg(&value, Some(&ty))?;
        Ok(e(ExprKind::Named(own_name(field)?, Box::new(value))))
    }

    /// The local a node that makes an object compiles its value into, and the class it makes,
    /// where the node has a pin of its own for each property the class exposes on spawn, which
    /// the compiler sets by name on the local after the call. Spawn Actor from Class is read with
    /// its finish instead.
    fn makes_with_spawn_pins(&self, s: &Cooked) -> Option<(String, String)> {
        let Cooked::Let { variable, value } = s else { return None };
        let Cooked::Local { variable: local } = variable.as_ref() else { return None };
        let call = match value.as_ref() {
            Cooked::Context { member, .. } => member.as_ref(),
            v => v,
        };
        let Cooked::Call { function, args } = call else { return None };
        let (owner, name) = function.split_once(':')?;
        let made = crate::nodes::compiled_from(owner, name)?;
        if made.node.made_inputs.is_none() || function == crate::nodes::SPAWN_BEGIN {
            return None;
        }
        let class = args.iter().find_map(|a| match a {
            Cooked::Object { path } if !path.rsplit('.').next().is_some_and(|o| o.starts_with("Default__")) => Some(path.clone()),
            _ => None,
        })?;
        Some((local.name.clone(), class))
    }

    /// The call that finishes a spawn begun before, read with the spawn as spawn(), at the
    /// transform the finish is given, which is the node's one pin the begin reads too.
    fn finishes_spawn(&mut self, v: &Cooked) -> Result<Option<Call>> {
        let Cooked::Call { function, args } = v else { return Ok(None) };
        if function != crate::nodes::SPAWN_FINISH {
            return Ok(None);
        }
        let Some(Cooked::Local { variable }) = args.first() else { return Ok(None) };
        let Some((mut spawn, _)) = self.spawning.remove(&variable.name) else { return Ok(None) };
        let (Some(transform), ExprKind::Call(_, spawn_args, _)) = (args.get(1), &mut spawn.kind) else {
            unexpected!("an actor's spawn finished with {} arguments", args.len());
        };
        spawn_args[1] = self.expr(transform)?;
        Ok(Some(Call::value(spawn, true, false)))
    }

    fn call_of(&mut self, v: &Cooked, object: Option<&Cooked>) -> Result<Call> {
        if let Cooked::Context { object, member, .. } = v {
            return self.call(member, Some(object));
        }
        if let Some(call) = self.finishes_spawn(v)? {
            return Ok(call);
        }
        // A conversion the compiler places between pins of types that differ only in their
        // precision or their containers' types, such as a Vector2D into a float 2D vector, as it
        // places a cast: the source wires the value itself, so the lift is the value.
        if let Cooked::Call { function, args } = v {
            if let (Some(_), [arg]) = (function.strip_prefix(TYPE_CONVERSIONS), args.as_slice()) {
                let value = self.expr(arg)?;
                return Ok(Call::value(value, true, true));
            }
        }
        let on = object.and_then(|o| self.class_of(o));
        let (owner, callee) = self.callee(v, on.as_deref())?;
        let is_static = match &callee {
            Callee::Lifted(f) => f.is_static,
            Callee::Native(sig) => sig.is_static,
        };
        // A static function is called on its class, whatever object the bytecode names, which is
        // usually the class's default object.
        let object = match object {
            Some(o) if !is_static => {
                let object = self.expr(o)?;
                Some(self.downcast(object, on.as_deref(), &owner)?)
            }
            // A call of a parent's version of a function this class overrides names the parent's
            // function itself, where any other call of it would find this class's override. It is
            // the editor's Call to Parent Function node, which super.Name() makes.
            None if !is_static && matches!(v, Cooked::Call { .. }) && owner != self.bp.class && self.overrides(&owner, v)? => Some(name("super")),
            _ => None,
        };
        let args: Vec<&Cooked> = match v {
            Cooked::Call { args, .. } | Cooked::VirtualCall { args, .. } => args.iter().collect(),
            _ => Vec::new(),
        };
        // The compiler refuses a call of a function that is not Blueprint callable, but as the
        // parent's version, so the mod's project must have let a Blueprint call this one.
        if let Callee::Native(sig) = &callee {
            if sig.not_callable && !matches!(&object, Some(Expr { kind: ExprKind::Name(n), .. }) if n == "super") {
                missing!("{}.{}, which the project's types make an event no Blueprint can call", short(&owner), call_function_name(v)?);
            }
        }
        match callee {
            Callee::Lifted(f) => self.lifted_call(&owner, &f, &args, object),
            Callee::Native(sig) => self.native_call(&owner, &sig, v, &args, object),
        }
    }

    fn lifted_call(&mut self, owner: &str, f: &super::program::Function, args: &[&Cooked], object: Option<Expr>) -> Result<Call> {
        // A return parameter is the call's value, not an argument. The rest are passed in the
        // order the function declares them, the world context a library function takes among them
        // wherever it is, which a source doesn't give.
        let declared: Vec<_> = f.params.iter().filter(|p| !p.ret).collect();
        if declared.len() < args.len() {
            unexpected!("a call of {} with {} arguments, which takes {}", f.name, args.len(), declared.len());
        }
        let (params, passed): (Vec<_>, Vec<&Cooked>) = declared.iter().zip(args).filter(|(p, _)| p.cooked != "__WorldContext").map(|(p, a)| (*p, *a)).unzip();
        let params: Vec<_> = params.into_iter().chain(declared.iter().skip(args.len()).filter(|p| p.cooked != "__WorldContext").copied()).collect();
        let missing = &params[passed.len()..];
        if let Some(p) = missing.iter().find(|p| p.dir != Dir::In) {
            unexpected!("a call of {} that leaves out {}, which is not an input", f.name, p.name);
        }
        let single_return = returns_value(f);
        let mut inputs = Vec::new();
        // The parameter each input is given to.
        let mut given = Vec::new();
        let mut outputs = Vec::new();
        let mut returns = f.params.iter().any(|p| p.ret);
        let mut ret_target = None;
        for (p, a) in params.iter().zip(passed) {
            match p.dir {
                Dir::In => {
                    inputs.push(self.arg(a, Some(&p.ty))?);
                    given.push(*p);
                }
                Dir::Ref => {
                    inputs.push(self.by_ref_arg(a, Some(&p.ty))?);
                    given.push(*p);
                }
                Dir::Out => {
                    let target = self.out_arg(a)?;
                    if single_return {
                        ret_target = Some(target);
                        returns = true;
                    } else {
                        outputs.push((target, p.name.clone()));
                    }
                }
            }
        }
        if !missing.is_empty() {
            for p in missing {
                inputs.push(self.program.zero(&p.ty)?);
                given.push(*p);
            }
            let names: Vec<String> = missing.iter().map(|p| p.name.clone()).collect();
            self.left_out(&f.name, &names);
        }
        // Each last argument that is its parameter's default is left out, as a source leaves it.
        let defaults = self.program.param_defaults(f)?;
        while let (Some(arg), Some(p)) = (inputs.last(), given.last()) {
            if defaults.get(&p.cooked) != Some(arg) {
                break;
            }
            inputs.pop();
            given.pop();
        }
        let expr = self.call_expr(owner, &f.name, f.is_static, inputs, object)?;
        // The only output is written as the function's return value, so the call is assigned.
        Ok(Call { outputs, value_to: ret_target, ..Call::value(expr, returns, f.pure) })
    }

    fn native_call(&mut self, owner: &str, sig: &crate::types::CompiledSignature, v: &Cooked, args: &[&Cooked], object: Option<Expr>) -> Result<Call> {
        let function = call_function_name(v)?;
        if sig.params.len() < args.len() {
            unexpected!("a call of {}.{function} with {} arguments, which takes {}", short(owner), args.len(), sig.params.len());
        }
        let missing = &sig.params[args.len()..];
        if let Some(p) = missing.iter().find(|p| p.dir != "in" || p.hidden) {
            unexpected!("a call of {}.{function} that leaves out {}, which is not an input a source gives", short(owner), p.name);
        }
        let mut inputs = Vec::new();
        let mut outputs = Vec::new();
        let mut resume = None;
        // A byte beside an enum's value is that enum's, as a Switch on Enum compares its
        // selection with each case's byte.
        let beside = args.iter().find_map(|a| self.enum_of(a));
        // An enum's value that loom's build writes out is a Make Literal Byte of it, which is the
        // byte itself.
        let args: Vec<Cooked> = args
            .iter()
            .map(|a| match beside {
                Some(_) => self.byte_of(a).unwrap_or(a).clone(),
                None => (*a).clone(),
            })
            .collect();
        for (p, a) in sig.params.iter().zip(&args) {
            if p.hidden {
                if sig.latent && p.ty == "struct:/Script/Engine.LatentActionInfo" {
                    resume = Some(latent_resume(a)?);
                }
                continue;
            }
            match p.dir.as_str() {
                "out" => outputs.push((self.out_arg(a)?, p.name.clone())),
                _ => {
                    let ty = match (PropTy::from_dump(&p.ty).ok(), &beside) {
                        (Some(PropTy::Byte), Some(path)) => Some(PropTy::Enum(path.clone())),
                        (ty, _) => ty,
                    };
                    inputs.push(if p.dir == "ref" { self.by_ref_arg(a, ty.as_ref())? } else { self.arg(a, ty.as_ref())? });
                }
            }
        }
        if !missing.is_empty() {
            for p in missing {
                let Ok(ty) = PropTy::from_dump(&p.ty) else {
                    unexpected!("a call of {}.{function} that leaves out {}, of a type with no zero", short(owner), p.name);
                };
                inputs.push(self.program.zero(&ty)?);
            }
            let names: Vec<String> = missing.iter().map(|p| p.name.clone()).collect();
            self.left_out(&format!("{}.{function}", short(owner)), &names);
        }
        // A struct's make function, as Loom's build makes the struct written out, `Vector(X: ..)`,
        // is the struct written out, each argument by its parameter's name.
        if let Some(path) = self.program.db.made_by(owner, &function)
            && outputs.is_empty()
            && sig.params.iter().all(|p| p.dir == "in" && !p.hidden)
            && sig.params.len() == inputs.len()
        {
            let fields = sig.params.iter().zip(&inputs).map(|(p, v)| (p.name.clone(), v.clone())).collect();
            return Ok(Call::value(e(ExprKind::Make(self.program.struct_name(path)?, fields)), true, true));
        }
        if let Some(mut call) = self.builtin(owner, &function, &inputs, &outputs, sig.has_return, sig.pure, beside.is_some())? {
            // An Add Component node wired to another actor adds the component to that actor.
            if let (Some(o), ExprKind::Call(name, args, _)) = (&object, &call.expr.kind)
                && name == "add_component"
                && !matches!(&o.kind, ExprKind::Name(n) if n == "self")
            {
                call.expr = e(ExprKind::Method(Box::new(o.clone()), name.clone(), args.clone()));
            }
            return Ok(call);
        }
        let expr = self.call_expr(owner, &function, sig.is_static, inputs, object)?;
        Ok(Call { outputs, resume, ..Call::value(expr, sig.has_return, sig.pure) })
    }

    /// A call of one of the engine's functions that loom writes as an operator, a conversion or
    /// a method, as the reference's page of built-ins lists them.
    /// `of_enum` is whether the call is given an enum's value.
    fn builtin(&mut self, owner: &str, function: &str, inputs: &[Expr], outputs: &[(Expr, String)], returns: bool, pure: bool, of_enum: bool) -> Result<Option<Call>> {
        let pure_value = |expr| Some(Call::value(expr, true, true));
        // A node a built-in makes, which compiles to a call whose inputs are the built-in's
        // arguments. An optional one at the end that the node was given nothing for is left out.
        if let Some(definition) = crate::nodes::compiled_from(owner, function) {
            if inputs.len() != definition.args.len() {
                unexpected!("{}'s node compiled to a call with {} arguments", definition.name, inputs.len());
            }
            let mut args = inputs.to_vec();
            while args.len() > definition.args.iter().filter(|a| !a.optional).count() && matches!(args.last().map(|a| &a.kind), Some(ExprKind::Null)) {
                args.pop();
            }
            return Ok(Some(Call::value(e(ExprKind::Call(definition.name.into(), args, false)), true, pure)));
        }
        // An Add Component node, which calls this with the name of a template the class holds,
        // is add_component() with the template written out.
        if owner == "/Script/Engine.Actor" && function == "AddComponent" {
            let [Expr { kind: ExprKind::Str(name), .. }, manual, transform, context, deferred] = inputs else {
                unexpected!("a component added with {} arguments", inputs.len())
            };
            if !matches!(context.kind, ExprKind::Name(ref n) if n == "self") || !matches!(deferred.kind, ExprKind::Bool(false)) {
                not_yet!("a component added with its template elsewhere, or finished later");
            }
            let template = self.bp.source.component_templates.iter().find(|t| t.name == *name).ok_or_else(|| refusal!(Unexpected, "a component added from {name}, a template the class does not hold"))?;
            let class = &template.class;
            let what = format!("the template {name}");
            let (values, held) = self.program.subobject_values(&self.bp.path, template, &what)?;
            if !held.is_empty() {
                not_yet!("what a default subobject of an Add Component node's template sets");
            }
            let fields = self.program.template_fields(class, &values, &what)?;
            let class_name = super::print::name(&self.program.class_name(class)?);
            let made = if fields.is_empty() { e(ExprKind::Name(class_name)) } else { e(ExprKind::Make(class_name, fields)) };
            let mut args = vec![made, transform.clone()];
            if !matches!(manual.kind, ExprKind::Bool(false)) {
                args.push(manual.clone());
            }
            return Ok(Some(Call::value(e(ExprKind::Call("add_component".into(), args, false)), true, false)));
        }
        // A Get Data Table Row node, which calls this and branches on what it returns. Its value
        // is pure, so it is written into the if that branches on it; anywhere else get_row() is
        // refused when the source is compiled.
        if owner == "/Script/Engine.DataTableFunctionLibrary" && function == "GetDataTableRowFromName" {
            let ([table, row_name], [(row, _)]) = (inputs, outputs) else {
                unexpected!("a data table row read with {} inputs and {} outputs", inputs.len(), outputs.len())
            };
            let args = vec![table.clone(), row_name.clone(), row.clone()];
            return Ok(Some(Call::value(e(ExprKind::Call("get_row".into(), args, false)), true, true)));
        }
        // load() and valid() of a soft reference, which are these calls of it. load() then casts
        // what it loads to the reference's class, which reading the cast leaves out.
        if owner == builtins::SYSTEM {
            let builtin = match function {
                "LoadAsset_Blocking" | "LoadClassAsset_Blocking" => Some(("load", false)),
                "IsValidSoftObjectReference" | "IsValidSoftClassReference" => Some(("valid", true)),
                _ => None,
            };
            if let (Some((name, pure)), [reference]) = (builtin, inputs) {
                return Ok(Some(Call::value(e(ExprKind::Call(name.into(), vec![reference.clone()], false)), true, pure)));
            }
        }
        // Loom's build writes `-x` as `0 - x`.
        for u in builtins::UNARY {
            if owner == builtins::MATH && u.function == function && u.zero_first && inputs.len() == 2 && matches!(inputs[0].kind, ExprKind::Int(0)) {
                let negated = match &inputs[1].kind {
                    ExprKind::Int(n) => ExprKind::Int(-n),
                    ExprKind::Float(n) => ExprKind::Float(-n),
                    _ => ExprKind::Unary(u.op, Box::new(inputs[1].clone())),
                };
                return Ok(pure_value(e(negated)));
            }
        }
        for op in builtins::OPERATORS {
            if let builtins::Lowering::Library { class, function: f, .. } = op.lowering {
                if class == owner && f == function && inputs.len() == 2 {
                    return Ok(pure_value(e(ExprKind::Binary(op.op, Box::new(inputs[0].clone()), Box::new(inputs[1].clone())))));
                }
            }
        }
        for u in builtins::UNARY {
            if owner == builtins::MATH && u.function == function && !u.zero_first && inputs.len() == 1 {
                // Loom's build writes `a != b` on enums as the negation of `a == b`.
                if let (UnaryOp::Not, ExprKind::Binary(BinaryOp::Eq, a, b)) = (u.op, &inputs[0].kind) {
                    return Ok(pure_value(e(ExprKind::Binary(BinaryOp::Ne, a.clone(), b.clone()))));
                }
                return Ok(pure_value(e(ExprKind::Unary(u.op, Box::new(inputs[0].clone())))));
            }
        }
        let call = |to: &str, value: Expr| e(ExprKind::Call(to.to_string(), vec![value], false));
        // An Enum to String node gives the display name as a string, which is text() of the value
        // made a string. Made text again, as text() of the value compiles to, it is text() alone.
        if owner == builtins::NODE_HELPER && function == "GetEnumeratorUserFriendlyName" {
            let [_, value] = inputs else { unexpected!("an enum's display name read with {} inputs", inputs.len()) };
            return Ok(pure_value(call("string", call("text", value.clone()))));
        }
        if owner == builtins::TEXT && function == "Conv_StringToText" {
            if let [Expr { kind: ExprKind::Call(to, args, false), .. }] = inputs {
                if let (true, [inner @ Expr { kind: ExprKind::Call(text, _, false), .. }]) = (to == "string", args.as_slice()) {
                    if text == "text" {
                        return Ok(pure_value(inner.clone()));
                    }
                }
            }
        }
        for c in builtins::CONVERSIONS {
            // A byte's conversion given an enum's value, as the editor wires one straight to the
            // byte's pin, is not the enum's conversion, which reads its name: `string()` of an
            // enum is its name and `KismetStringLibrary.Conv_ByteToString()` of it its number.
            if of_enum && c.from == builtins::Kind::Byte {
                continue;
            }
            if let [step] = c.steps {
                // A step that reads the value's enum takes it first.
                let value = match (step.of_enum, inputs) {
                    (None, [value]) | (Some(_), [_, value]) => value,
                    _ => continue,
                };
                if step.class == owner && step.function == function {
                    return Ok(pure_value(call(c.to, value.clone())));
                }
            }
        }
        let prefix = match owner {
            builtins::ARRAY => "Array_",
            builtins::SET => "Set_",
            builtins::MAP => "Map_",
            _ => return Ok(None),
        };
        match function {
            // Reading an item is indexing.
            "Array_Get" if inputs.len() == 2 && outputs.len() == 1 => {
                let item = e(ExprKind::Index(Box::new(inputs[0].clone()), Box::new(inputs[1].clone())));
                return Ok(Some(Call { value_to: Some(outputs[0].0.clone()), ..Call::value(item, true, true) }));
            }
            // Setting a key is what `map[key] = value` is built into.
            "Map_Add" if inputs.len() == 3 && outputs.is_empty() && !returns => {
                // The key and the value were passed by reference only to Add, and are values in
                // `map[key] = value`.
                for input in &inputs[1..] {
                    if let ExprKind::Name(n) = &input.kind {
                        self.by_ref.remove(n);
                    }
                }
                let at = e(ExprKind::Index(Box::new(inputs[0].clone()), Box::new(inputs[1].clone())));
                return Ok(Some(Call { value_to: Some(at), ..Call::value(inputs[2].clone(), true, false) }));
            }
            // Setting an item, with the array left its size, is what `array[i] = value` is built into.
            "Array_Set" if inputs.len() == 4 && matches!(inputs[3].kind, ExprKind::Bool(false)) && outputs.is_empty() && !returns => {
                for input in &inputs[1..3] {
                    if let ExprKind::Name(n) = &input.kind {
                        self.by_ref.remove(n);
                    }
                }
                let at = e(ExprKind::Index(Box::new(inputs[0].clone()), Box::new(inputs[1].clone())));
                return Ok(Some(Call { value_to: Some(at), ..Call::value(inputs[2].clone(), true, false) }));
            }
            "Map_Find" if inputs.len() == 2 && outputs.len() == 1 => {
                // What the map holds for the key, or the value type's zero, which is what
                // map[key] gives; and whether it holds one.
                let value = e(ExprKind::Index(Box::new(inputs[0].clone()), Box::new(inputs[1].clone())));
                let found = e(ExprKind::Method(Box::new(inputs[0].clone()), "Contains".into(), vec![inputs[1].clone()]));
                return Ok(Some(Call { reads: vec![(outputs[0].0.clone(), value)], ..Call::value(found, true, true) }));
            }
            _ => {}
        }
        // Any other function of the library whose name has its prefix is a method of the
        // container it is called on, which is its first argument: Array_RemoveItem(Items, 4) is
        // Items.RemoveItem(4). One without the prefix, such as SortIntArray, is called on the
        // library.
        let Some(method) = function.strip_prefix(prefix) else { return Ok(None) };
        let (target, rest) = inputs.split_first().ok_or_else(|| refusal!(Unexpected, "{function} with no container"))?;
        let expr = e(ExprKind::Method(Box::new(target.clone()), method.to_string(), rest.to_vec()));
        Ok(Some(Call { outputs: outputs.to_vec(), ..Call::value(expr, returns, pure) }))
    }

    /// `Class.f(args)` for a static function, `object.f(args)` for one called on an object, and
    /// `f(args)` for one of this Blueprint's own.
    fn call_expr(&self, owner: &str, function: &str, is_static: bool, args: Vec<Expr>, object: Option<Expr>) -> Result<Expr> {
        if is_static {
            if self.library && owner == self.bp.class {
                return Ok(e(ExprKind::Call(function.to_string(), args, builtins::function(function).is_some())));
            }
            let class = self.program.class_value(owner)?;
            return Ok(e(ExprKind::Method(Box::new(name(&class)), function.to_string(), args)));
        }
        match object {
            Some(o) if !matches!(&o.kind, ExprKind::Name(n) if n == "self") => Ok(e(ExprKind::Method(Box::new(o), function.to_string(), args))),
            _ => Ok(e(ExprKind::Call(function.to_string(), args, builtins::function(function).is_some()))),
        }
    }

    /// An argument, written for the parameter's type where a literal needs it, such as a byte
    /// that is an enum's value.
    fn arg(&mut self, v: &Cooked, ty: Option<&PropTy>) -> Result<Expr> {
        // An array or a set written out holds items of its item's type, such as enum values.
        if let (Some(PropTy::Array(item) | PropTy::Set(item)), Cooked::ArrayConst { items } | Cooked::SetConst { items }) = (ty, v) {
            let mut out = Vec::new();
            for i in items {
                out.push(self.arg(i, Some(item))?);
            }
            return Ok(if out.is_empty() { e(ExprKind::EmptyArray) } else { e(ExprKind::ArrayLiteral(out)) });
        }
        // The VM passes an object as it is, whatever class the parameter takes, so a cooked call
        // may pass one of a class unrelated to the parameter's, as a mod's widget of the same name
        // as the game's. No source can pass it, and a cast would give none.
        if let (Some(PropTy::Object(taken)), Some(given)) = (ty, self.class_of(v))
            && !self.program.is_subclass(&given, taken)
            && !self.program.is_subclass(taken, &given)
        {
            // A mod's own class of the same name as the game's is a copy of it, which the mod's
            // project had the game's assets take in place of their own; the game's take only
            // their own, as a project with the game's assets has them.
            if given.rsplit('.').next() == taken.rsplit('.').next() {
                missing!("{given}, the mod's own class of the name of the game's {taken}, passed where the game takes its own: the mod's project made the game's assets take its copy, and here they take only {}", short(taken));
            }
            cannot!("an object of {given} passed where {taken} is taken, which neither derives from");
        }
        if let Some(PropTy::Enum(path)) = ty {
            let n = match v {
                Cooked::Byte { value } => Some(i64::from(*value)),
                Cooked::Int { value } => Some(i64::try_from(*value).unwrap_or(0)),
                _ => None,
            };
            if let Some(n) = n {
                return self.program.enum_number(path, n);
            }
            // A byte that is no enum's value, made the enum's, as a Byte to Enum node does: the
            // enum called with it, as the source wrote it.
            if self.plain_byte(v) {
                let name = self.program.enum_name(path)?;
                self.enum_calls.insert(name.clone());
                return Ok(e(ExprKind::Call(name, vec![self.expr(v)?], false)));
            }
        }
        self.expr(v)
    }

    /// The class load() casts what a call loads back to, if the call is load()'s of a variable that
    /// holds a soft reference: the class the reference promises.
    fn loaded_class(&self, v: &Cooked) -> Option<String> {
        let Cooked::Call { function, args } = v else { return None };
        let (owner, name) = function.split_once(':')?;
        if owner != builtins::SYSTEM || !matches!(name, "LoadAsset_Blocking" | "LoadClassAsset_Blocking") {
            return None;
        }
        let [Cooked::Local { variable } | Cooked::LocalOut { variable } | Cooked::Instance { variable } | Cooked::Default { variable }] = args.as_slice() else {
            return None;
        };
        match self.program.variable_ty(variable).ok()? {
            PropTy::SoftObject(class) | PropTy::SoftClass(class) => Some(class),
            _ => None,
        }
    }

    /// Whether a value is a byte, and no enum's value: a variable or a struct's field of type
    /// byte.
    fn plain_byte(&self, v: &Cooked) -> bool {
        let ty = match v {
            Cooked::Local { variable } | Cooked::LocalOut { variable } | Cooked::Instance { variable } | Cooked::Default { variable } => self.program.variable_ty(variable).ok(),
            Cooked::StructMember { variable, .. } => {
                let (owner, cooked) = (&variable.owner, &variable.name);
                let name = if from_script(owner) { self.program.field_spelling(owner, cooked) } else { field_name(cooked).to_string() };
                self.program.struct_fields(owner).ok().and_then(|fields| fields.into_iter().find(|(n, _)| *n == name).map(|(_, ty)| ty))
            }
            _ => None,
        };
        matches!(ty, Some(PropTy::Byte))
    }

    /// An argument to a parameter taken by reference, which is a variable: a local passed so,
    /// or a field of one, as a pure node's output broken out on the pin, is kept one rather than
    /// written in place of its value.
    fn by_ref_arg(&mut self, v: &Cooked, ty: Option<&PropTy>) -> Result<Expr> {
        let arg = self.arg(v, ty)?;
        let mut root = &arg;
        while let ExprKind::Member(object, _) = &root.kind {
            root = object;
        }
        if let ExprKind::Name(n) = &root.kind {
            self.by_ref.insert(n.clone());
        }
        Ok(arg)
    }

    /// The byte a value is when it is written out through Make Literal Byte, directly or in a
    /// local set to one.
    fn byte_of<'v>(&'v self, v: &'v Cooked) -> Option<&'v Cooked> {
        if let Some(byte) = literal_byte(v) {
            return Some(byte);
        }
        let Cooked::Local { variable } = v else { return None };
        self.literal_bytes.get(&variable.name)
    }

    /// The enum a variable, a struct's field or an array's item holds, when it holds one.
    fn enum_of(&self, v: &Cooked) -> Option<String> {
        if let Some(path) = enum_of(self.program, v) {
            return Some(path);
        }
        if let Cooked::ArrayGetByRef { array, .. } = v {
            let (Cooked::Local { variable } | Cooked::LocalOut { variable } | Cooked::Instance { variable } | Cooked::Default { variable }) = array.as_ref() else { return None };
            return match self.program.variable_ty(variable).ok()? {
                PropTy::Array(item) => match *item {
                    PropTy::Enum(path) => Some(path),
                    _ => None,
                },
                _ => None,
            };
        }
        let Cooked::StructMember { variable, .. } = v else { return None };
        let (owner, cooked) = (&variable.owner, &variable.name);
        let name = if from_script(owner) { self.program.field_spelling(owner, cooked) } else { field_name(cooked).to_string() };
        match self.program.struct_fields(owner).ok()?.into_iter().find(|(n, _)| *n == name)?.1 {
            PropTy::Enum(path) => Some(path),
            _ => None,
        }
    }

    /// A Select node: the value of the option its index picks. The compiler numbers the options
    /// 0, 1, ... in the index's type, so a bool index picks between false and true, and names
    /// them by value on an enum. An index none matches gives the default term, a local the
    /// compiler never sets, which holds its type's zero.
    fn select(&mut self, index: &Cooked, cases: &[(Cooked, Cooked)], default: &Cooked) -> Result<Expr> {
        if cases.is_empty() {
            unexpected!("a Select with no options");
        }
        let tokens: HashSet<&str> = cases.iter().map(|(value, _)| token(value)).collect();

        // On a bool, the option for true, else the one for false.
        if tokens.iter().all(|t| matches!(*t, "EX_True" | "EX_False")) {
            let option = |want: bool| cases.iter().find(|(value, _)| matches!(value, Cooked::Bool { value } if *value == want)).map(|(_, term)| term);
            let (Some(yes), Some(no)) = (option(true), option(false)) else {
                unexpected!("a Select on a bool without both options");
            };
            let cond = self.expr(index)?;
            let (yes, no) = (self.expr(yes)?, self.expr(no)?);
            return Ok(e(ExprKind::If(Box::new(cond), Box::new(yes), Box::new(no))));
        }

        let ty = match (tokens.iter().copied().collect::<Vec<_>>().as_slice(), self.enum_of(index)) {
            (["EX_IntConst"], _) => None,
            (["EX_ByteConst"], Some(path)) => Some(PropTy::Enum(path)),
            (["EX_ByteConst"], None) => not_yet!("a Select on a byte or on an enum not read from a variable"),
            (other, _) => unexpected!("a Select whose options are numbered with {other:?}"),
        };
        let value = self.expr(index)?;
        let mut arms = Vec::new();
        for (option, term) in cases {
            arms.push((vec![self.arg(option, ty.as_ref())?], self.expr(term)?));
        }
        let otherwise = self.expr(default)?;
        Ok(e(ExprKind::Match(Box::new(value), arms, Box::new(otherwise))))
    }

    /// A variable an out argument writes.
    fn out_arg(&mut self, v: &Cooked) -> Result<Expr> {
        if let Cooked::Local { variable } | Cooked::LocalOut { variable } = v {
            self.out_args.insert(variable.name.clone());
        }
        self.expr(v)
    }

    pub fn expr(&mut self, v: &Cooked) -> Result<Expr> {
        Ok(match v {
            Cooked::Local { variable } | Cooked::LocalOut { variable } => {
                let n = &variable.name;
                if n == "__WorldContext" {
                    cannot!("the world context read other than as a call's");
                }
                // Only what a class exposes on spawn is set on an actor before it is finished.
                if self.spawning.contains_key(n) {
                    not_yet!("an actor read before it finishes spawning, other than to set a property its class exposes on spawn");
                }
                name(&self.local_name(n))
            }
            Cooked::Instance { variable } | Cooked::Default { variable } => {
                let n = &member_name(variable);
                // A parameter keeps its name, which a member may have too; a bare name is the
                // parameter, so the member is read through self.
                if self.names.values().any(|local| local == n) || self.params_elsewhere.contains(n) {
                    e(ExprKind::Member(Box::new(name("self")), n.clone()))
                } else {
                    name(n)
                }
            }
            Cooked::Context { object, member, .. } => {
                if is_call(member) {
                    let call = self.call(member, Some(object))?;
                    if !call.outputs.is_empty() || call.value_to.is_some() || !call.reads.is_empty() {
                        unexpected!("a call with outputs inside an expression");
                    }
                    return Ok(call.expr);
                }
                // The bytecode may reach a subclass's property through an object of its base,
                // as when a pin of the base was wired to the property's target, and the VM
                // takes the object as the subclass. A source says so with a cast.
                let on = self.class_of(object);
                let mut object = self.expr(object)?;
                if let Cooked::Instance { variable } = member.as_ref() {
                    object = self.downcast(object, on.as_deref(), &variable.owner)?;
                }
                let member = match member.as_ref() {
                    Cooked::Instance { variable } | Cooked::Default { variable } => member_name(variable),
                    Cooked::Local { variable } => variable.name.clone(),
                    other => not_yet!("a member read through {:?}", Some(token(other))),
                };
                e(ExprKind::Member(Box::new(object), member))
            }
            Cooked::StructMember { variable, value } => {
                let (owner, cooked) = (&variable.owner, &variable.name);
                // A Blueprint reads no integer narrower or wider than its own; one the project's
                // types make one was something a Blueprint could read in the mod's project.
                if let Some(loom_cooked::Type::Sized { width }) = variable.property.as_ref().map(|p| &p.ty) {
                    missing!("{}'s {cooked}, which the project's types make a {width}, which no Blueprint can read", short(owner));
                }
                let member = if from_script(owner) { self.program.field_spelling(owner, cooked) } else { field_name(cooked).to_string() };
                e(ExprKind::Member(Box::new(self.expr(value)?), member))
            }
            Cooked::ArrayGetByRef { array, index } => e(ExprKind::Index(Box::new(self.expr(array)?), Box::new(self.expr(index)?))),
            Cooked::SelfObject => {
                if self.library {
                    unexpected!("self in a function library");
                }
                name("self")
            }
            Cooked::Int { value } => e(ExprKind::Int(i64::try_from(*value).map_err(|_| refusal!(Unexpected, "the integer {value}, which no int64 holds"))?)),
            Cooked::Byte { value } => e(ExprKind::Int(i64::from(*value))),
            Cooked::Float { value } => e(ExprKind::Float(*value)),
            Cooked::String { value } | Cooked::Name { value } => e(ExprKind::Str(value.clone())),
            Cooked::Text { value } => match value {
                loom_cooked::TextValue::Source(source) => e(ExprKind::Str(source.clone())),
                loom_cooked::TextValue::Text(text) => e(super::program::text_expr(text)),
            },
            Cooked::Bool { value } | Cooked::BitField { value } => e(ExprKind::Bool(*value)),
            Cooked::NoObject | Cooked::NoInterface => e(ExprKind::Null),
            Cooked::Object { path } => {
                let object = object_name(path);
                if object.starts_with("Default__") {
                    cannot!("the class default object {object} read as a value");
                }
                // A class is written by its name where it has one, as code names a class.
                if self.program.is_class(path) {
                    let class = self.program.class_value(path)?;
                    if class.starts_with('/') { e(ExprKind::Path(class)) } else { name(&class) }
                } else {
                    e(ExprKind::Path(path.clone()))
                }
            }
            Cooked::StructConst { structure, fields } => self.struct_const(structure, fields)?,
            // A vector or a rotator written out, as a node's pin holds one.
            Cooked::Vector { x, y, z } => self.math_const("/Script/CoreUObject.Vector", &[("X", *x), ("Y", *y), ("Z", *z)])?,
            Cooked::Rotator { pitch, yaw, roll } => self.math_const("/Script/CoreUObject.Rotator", &[("Pitch", *pitch), ("Yaw", *yaw), ("Roll", *roll)])?,
            Cooked::Transform { rotation, translation, scale } => self.transform_const(rotation, translation, scale)?,
            Cooked::ArrayConst { items } | Cooked::SetConst { items } => {
                let mut out = Vec::new();
                for item in items {
                    out.push(self.expr(item)?);
                }
                if out.is_empty() { e(ExprKind::EmptyArray) } else { e(ExprKind::ArrayLiteral(out)) }
            }
            Cooked::Cast { conversion, value } => match conversion {
                // loom's float is a double, as Blueprint's is, so these convert nothing it sees.
                Conversion::DoubleToFloat | Conversion::FloatToDouble => self.expr(value)?,
                Conversion::ObjectToBool | Conversion::InterfaceToBool => {
                    e(ExprKind::Binary(BinaryOp::Ne, Box::new(self.expr(value)?), Box::new(e(ExprKind::Null))))
                }
                Conversion::ObjectToInterface => not_yet!("the conversion CST_ObjectToInterface"),
            },
            // An object or a class to a class, an object to an interface, an interface to another,
            // or back to an object: each is the value as that class, or none, as loom's cast gives
            // it.
            // What load() loaded, cast back to its reference's class, is load() itself, which
            // casts it.
            Cooked::DynamicCast { class, value } | Cooked::MetaCast { class, value }
                if matches!(value.as_ref(), Cooked::Local { variable } if self.loads.get(&variable.name) == Some(class)) =>
            {
                self.expr(value)?
            }
            Cooked::DynamicCast { class, value }
            | Cooked::MetaCast { class, value }
            | Cooked::ObjectToInterface { interface: class, value }
            | Cooked::CrossInterface { interface: class, value }
            | Cooked::InterfaceToObject { class, value } => {
                let target = self.expr(value)?;
                // cast() takes the class as a name, which a path is too, in backticks.
                let class = name(&self.program.class_value(class)?);
                e(ExprKind::Call("cast".into(), vec![target, class], false))
            }
            Cooked::InterfaceContext { value } => self.expr(value)?,
            Cooked::Switch { index, cases, default } => self.select(index, cases, default)?,
            _ if is_call(v) => {
                let call = self.call(v, None)?;
                if !call.outputs.is_empty() || call.value_to.is_some() || !call.reads.is_empty() {
                    unexpected!("a call with outputs inside an expression");
                }
                call.expr
            }
            other => not_yet!("{} as a value", token(other)),
        })
    }

    /// A struct of numbers from its constant, each field named as the struct names it.
    fn math_const(&mut self, path: &str, fields: &[(&str, f64)]) -> Result<Expr> {
        let made = fields.iter().map(|(f, n)| (f.to_string(), e(ExprKind::Float(*n)))).collect();
        Ok(e(ExprKind::Make(self.program.struct_name(path)?, made)))
    }

    /// A transform, as code makes one: from a location, a rotator and a scale, which is left out
    /// when it is 1. The constant holds its rotation as a quaternion, turned into a rotator as
    /// the engine does.
    fn transform_const(&mut self, rotation: &[f64; 4], translation: &[f64; 3], scale: &[f64; 3]) -> Result<Expr> {
        let [x, y, z, w] = *rotation;
        let (pitch, yaw, roll) = rotator_of(x, y, z, w);
        let made = |path: &str, fields: &[&str], values: &[f64]| -> Result<Expr> {
            // `+ 0.0` makes a negative zero zero.
            let fields = fields.iter().zip(values).map(|(f, n)| (f.to_string(), e(ExprKind::Float(*n + 0.0)))).collect();
            Ok(e(ExprKind::Make(self.program.struct_name(path)?, fields)))
        };
        const VECTOR: &str = "/Script/CoreUObject.Vector";
        let xyz = ["X", "Y", "Z"];
        let mut fields = vec![
            ("Location".to_string(), made(VECTOR, &xyz, translation)?),
            ("Rotation".to_string(), made("/Script/CoreUObject.Rotator", &["Pitch", "Yaw", "Roll"], &[pitch, yaw, roll])?),
        ];
        if *scale != [1.0, 1.0, 1.0] {
            fields.push(("Scale".to_string(), made(VECTOR, &xyz, scale)?));
        }
        Ok(e(ExprKind::Make(self.program.struct_name("/Script/CoreUObject.Transform")?, fields)))
    }

    fn struct_const(&mut self, path: &str, values: &[Cooked]) -> Result<Expr> {
        let fields = self.program.struct_fields(path)?;
        // A constant holds no value for a field that is transient or only in the editor, as each
        // of AssetData's is. One that holds none is the struct with no fields given, which is how
        // loom builds it back.
        if values.is_empty() {
            return Ok(e(self.program.made(path, self.program.struct_name(path)?, Vec::new())));
        }
        if fields.len() != values.len() {
            unexpected!("a {} constant with {} values for {} fields", short(path), values.len(), fields.len());
        }
        // A field left at its zero is left out, as a struct written in a source leaves it.
        let mut made = Vec::new();
        for ((n, ty), value) in fields.iter().zip(values) {
            // An empty map is the field's zero, as an unset struct pin's default holds it.
            if matches!(value, Cooked::MapConst { entries } if entries.is_empty()) {
                continue;
            }
            let value = self.arg(value, Some(ty))?;
            if !self.program.is_zero(ty, &value) {
                made.push((n.clone(), value));
            }
        }
        Ok(e(self.program.made(path, self.program.struct_name(path)?, made)))
    }
}

/// A built-in's call given a value by name, after its arguments.
fn give_by_name(call: &mut Expr, named: Expr) -> Result<()> {
    let ExprKind::Call(name, args, _) = &mut call.kind else { unexpected!("a property set by name on what a node made, whose value is not the node's built-in") };
    let ExprKind::Named(field, _) = &named.kind else { unreachable!("a value by name") };
    if args.iter().any(|a| matches!(&a.kind, ExprKind::Named(n, _) if n == field)) {
        unexpected!("{field} set twice on what {name}() made");
    }
    args.push(named);
    Ok(())
}

/// Whether a call only changes a container the function holds itself: a call of the array, set
/// or map library on one of its locals or outputs, as filling a local is built. A pure function
/// may make that, so it does not make the function `pure mut`.
fn changes_only_a_local(v: &Cooked) -> bool {
    let v = match v {
        Cooked::Context { member, .. } => member.as_ref(),
        v => v,
    };
    let Cooked::Call { function, args } = v else { return false };
    let Some((owner, _)) = function.split_once(':') else { return false };
    matches!(owner, builtins::ARRAY | builtins::SET | builtins::MAP) && matches!(args.first(), Some(Cooked::Local { .. } | Cooked::LocalOut { .. }))
}

/// A call as the lifter reads it.
pub struct Call {
    pub expr: Expr,
    /// Variables that receive the call's outputs, each read from the call's record by name.
    pub outputs: Vec<(Expr, String)>,
    /// The variable an out argument passes for the call's only output, when the call is written
    /// as giving that output as its value.
    pub value_to: Option<Expr>,
    /// Other variables an out argument passes, each set to a value computed from the inputs, as
    /// `Array_Get`'s item is `array[index]`.
    pub reads: Vec<(Expr, Expr)>,
    pub returns: bool,
    pub pure: bool,
    pub resume: Option<usize>,
}

/// Whether any statement sets a local.
fn sets_local(statements: &[loom_cooked::Statement], name: &str) -> bool {
    statements.iter().any(|s| variable_of(&s.expr) == Some(name))
}

fn variable_of(c: &Cooked) -> Option<&str> {
    match c {
        Cooked::Let { variable, .. } => match variable.as_ref() {
            Cooked::Local { variable } | Cooked::LocalOut { variable } => Some(&variable.name),
            _ => None,
        },
        Cooked::LetOnPersistentFrame { variable, .. } => Some(&variable.name),
        _ => None,
    }
}

/// The class whose functions the compiler calls to convert a value between types that differ only
/// in their precision, or containers of such types. Blueprints cannot call them, so the project's
/// types leave them out.
const TYPE_CONVERSIONS: &str = "/Script/Engine.BlueprintTypeConversions:Convert";

impl Call {
    fn value(expr: Expr, returns: bool, pure: bool) -> Call {
        Call { expr, outputs: Vec::new(), value_to: None, reads: Vec::new(), returns, pure, resume: None }
    }
}

fn returns_value(f: &super::program::Function) -> bool {
    let outs: Vec<_> = f.params.iter().filter(|p| p.dir == Dir::Out).collect();
    outs.len() == 1 && outs[0].cooked == "ReturnValue"
}

fn callee_pure(c: &Callee) -> bool {
    match c {
        Callee::Lifted(f) => f.pure,
        Callee::Native(sig) => sig.pure,
    }
}

/// The engine's name for an expression's token, as a refusal names it.
pub(super) fn token(v: &Cooked) -> &str {
    match v {
        Cooked::Jump { .. } => "EX_Jump",
        Cooked::JumpIfNot { .. } => "EX_JumpIfNot",
        Cooked::PushExecutionFlow { .. } => "EX_PushExecutionFlow",
        Cooked::PopExecutionFlow => "EX_PopExecutionFlow",
        Cooked::PopExecutionFlowIfNot { .. } => "EX_PopExecutionFlowIfNot",
        Cooked::ComputedJump { .. } => "EX_ComputedJump",
        Cooked::Return => "EX_Return",
        Cooked::EndOfScript => "EX_EndOfScript",
        Cooked::Nothing => "EX_Nothing",
        Cooked::Let { .. } => "EX_Let",
        Cooked::LetOnPersistentFrame { .. } => "EX_LetValueOnPersistentFrame",
        Cooked::SetArray { .. } => "EX_SetArray",
        Cooked::SetSet { .. } => "EX_SetSet",
        Cooked::SetMap { .. } => "EX_SetMap",
        Cooked::BindDelegate { .. } => "EX_BindDelegate",
        Cooked::AddMulticastDelegate { .. } => "EX_AddMulticastDelegate",
        Cooked::RemoveMulticastDelegate { .. } => "EX_RemoveMulticastDelegate",
        Cooked::ClearMulticastDelegate { .. } => "EX_ClearMulticastDelegate",
        Cooked::CallMulticastDelegate { .. } => "EX_CallMulticastDelegate",
        Cooked::Call { .. } => "EX_FinalFunction",
        Cooked::VirtualCall { .. } => "EX_VirtualFunction",
        Cooked::Local { .. } => "EX_LocalVariable",
        Cooked::LocalOut { .. } => "EX_LocalOutVariable",
        Cooked::Instance { .. } => "EX_InstanceVariable",
        Cooked::Default { .. } => "EX_DefaultVariable",
        Cooked::Context { fail_silent: false, .. } => "EX_Context",
        Cooked::Context { fail_silent: true, .. } => "EX_Context_FailSilent",
        Cooked::InterfaceContext { .. } => "EX_InterfaceContext",
        Cooked::StructMember { .. } => "EX_StructMemberContext",
        Cooked::ArrayGetByRef { .. } => "EX_ArrayGetByRef",
        Cooked::SelfObject => "EX_Self",
        Cooked::Int { .. } => "EX_IntConst",
        Cooked::Byte { .. } => "EX_ByteConst",
        Cooked::Float { .. } => "EX_FloatConst",
        Cooked::Bool { value: true } => "EX_True",
        Cooked::Bool { value: false } => "EX_False",
        Cooked::BitField { .. } => "EX_BitFieldConst",
        Cooked::String { .. } => "EX_StringConst",
        Cooked::Name { .. } => "EX_NameConst",
        Cooked::Text { .. } => "EX_TextConst",
        Cooked::Object { .. } => "EX_ObjectConst",
        Cooked::NoObject => "EX_NoObject",
        Cooked::NoInterface => "EX_NoInterface",
        Cooked::StructConst { .. } => "EX_StructConst",
        Cooked::Vector { .. } => "EX_VectorConst",
        Cooked::Rotator { .. } => "EX_RotationConst",
        Cooked::Transform { .. } => "EX_TransformConst",
        Cooked::ArrayConst { .. } => "EX_ArrayConst",
        Cooked::SetConst { .. } => "EX_SetConst",
        Cooked::MapConst { .. } => "EX_MapConst",
        Cooked::SkipOffset { .. } => "EX_SkipOffsetConst",
        Cooked::Cast { .. } => "EX_Cast",
        Cooked::DynamicCast { .. } => "EX_DynamicCast",
        Cooked::MetaCast { .. } => "EX_MetaCast",
        Cooked::ObjectToInterface { .. } => "EX_ObjToInterfaceCast",
        Cooked::CrossInterface { .. } => "EX_CrossInterfaceCast",
        Cooked::InterfaceToObject { .. } => "EX_InterfaceToObjCast",
        Cooked::Switch { .. } => "EX_SwitchValue",
        Cooked::Unsupported { engine } => engine,
    }
}

/// The expressions an expression holds.
pub(super) fn children(v: &Cooked) -> Vec<&Cooked> {
    match v {
        Cooked::JumpIfNot { condition: a, .. }
        | Cooked::PopExecutionFlowIfNot { condition: a }
        | Cooked::ComputedJump { offset: a }
        | Cooked::LetOnPersistentFrame { value: a, .. }
        | Cooked::ClearMulticastDelegate { dispatcher: a }
        | Cooked::InterfaceContext { value: a }
        | Cooked::StructMember { value: a, .. }
        | Cooked::Cast { value: a, .. }
        | Cooked::DynamicCast { value: a, .. }
        | Cooked::MetaCast { value: a, .. }
        | Cooked::ObjectToInterface { value: a, .. }
        | Cooked::CrossInterface { value: a, .. }
        | Cooked::InterfaceToObject { value: a, .. } => vec![a],
        Cooked::Let { variable: a, value: b }
        | Cooked::BindDelegate { delegate: a, object: b, .. }
        | Cooked::AddMulticastDelegate { dispatcher: a, delegate: b }
        | Cooked::RemoveMulticastDelegate { dispatcher: a, delegate: b }
        | Cooked::Context { object: a, member: b, .. }
        | Cooked::ArrayGetByRef { array: a, index: b } => vec![a, b],
        Cooked::SetArray { array: a, items } | Cooked::SetSet { set: a, items } | Cooked::CallMulticastDelegate { dispatcher: a, args: items, .. } => {
            std::iter::once(a.as_ref()).chain(items).collect()
        }
        Cooked::SetMap { map, entries } => std::iter::once(map.as_ref()).chain(entries.iter().flat_map(|(k, v)| [k, v])).collect(),
        Cooked::Call { args: items, .. }
        | Cooked::VirtualCall { args: items, .. }
        | Cooked::StructConst { fields: items, .. }
        | Cooked::ArrayConst { items }
        | Cooked::SetConst { items } => items.iter().collect(),
        Cooked::MapConst { entries } => entries.iter().flat_map(|(k, v)| [k, v]).collect(),
        Cooked::Switch { index, cases, default } => {
            std::iter::once(index.as_ref()).chain(cases.iter().flat_map(|(k, v)| [k, v])).chain(std::iter::once(default.as_ref())).collect()
        }
        _ => Vec::new(),
    }
}

/// Whether an expression holds a map constant anywhere in it.
/// The function, the object, the property's name and the value of a call that sets a property
/// by its name, as `KismetSystemLibrary.SetDoublePropertyByName(Object, "Waited", 0.0)`. The call
/// may be made through the library's default object, which a static call ignores.
fn by_name_set(v: &Cooked) -> Option<(&str, &Cooked, &str, &Cooked)> {
    let (function, args) = match v {
        Cooked::Call { function, args } => (function, args),
        Cooked::Context { object, member, .. } if matches!(object.as_ref(), Cooked::Object { path } if path == "/Script/Engine.Default__KismetSystemLibrary") => return by_name_set(member),
        _ => return None,
    };
    let called = function.strip_prefix("/Script/Engine.KismetSystemLibrary:Set")?;
    if !called.ends_with("PropertyByName") {
        return None;
    }
    match args.as_slice() {
        [object, Cooked::Name { value: property }, value] => Some((function, object, property, value)),
        _ => None,
    }
}

fn holds_map_const(v: &Cooked) -> bool {
    match v {
        Cooked::MapConst { .. } => true,
        // A struct constant's empty map is its field's zero, which the struct is written without.
        Cooked::StructConst { fields, .. } => fields.iter().any(|f| !matches!(f, Cooked::MapConst { entries } if entries.is_empty()) && holds_map_const(f)),
        _ => children(v).into_iter().any(holds_map_const),
    }
}

fn is_call(v: &Cooked) -> bool {
    match v {
        Cooked::Call { .. } | Cooked::VirtualCall { .. } => true,
        Cooked::Context { member, .. } => is_call(member),
        _ => false,
    }
}

fn call_function_name(v: &Cooked) -> Result<String> {
    match v {
        Cooked::Call { function, .. } => Ok(split_function(function)?.1.to_string()),
        Cooked::VirtualCall { function, .. } => Ok(function.clone()),
        other => unexpected!("{} where a call should be", token(other)),
    }
}

/// The byte a call of Make Literal Byte makes, when it is written out.
fn literal_byte(v: &Cooked) -> Option<&Cooked> {
    let (Cooked::Call { args, .. } | Cooked::VirtualCall { args, .. }) = v else { return None };
    if call_function_name(v).ok()? != "MakeLiteralByte" {
        return None;
    }
    args.first().filter(|byte| matches!(byte, Cooked::Byte { .. }))
}

/// The enum a variable read holds, when its property says.
fn enum_of(program: &Program, v: &Cooked) -> Option<String> {
    // Another object's property is its member, read in that object's context.
    if let Cooked::Context { member, .. } = v {
        return enum_of(program, member);
    }
    let (Cooked::Local { variable } | Cooked::LocalOut { variable } | Cooked::Instance { variable } | Cooked::Default { variable }) = v else {
        return None;
    };
    match program.variable_ty(variable).ok()? {
        PropTy::Enum(path) => Some(path),
        _ => None,
    }
}

/// Where a latent call's LatentActionInfo says the event graph resumes.
pub(super) fn latent_resume(v: &Cooked) -> Result<usize> {
    let Some(linkage) = (match v {
        Cooked::StructConst { fields, .. } => fields.first(),
        _ => None,
    }) else {
        unexpected!("a LatentActionInfo that is not a constant")
    };
    match linkage {
        Cooked::SkipOffset { to } => Ok(*to as usize),
        Cooked::Int { value } => usize::try_from(*value).map_err(|_| refusal!(Unexpected, "a resume offset that is not a number")),
        other => unexpected!("a LatentActionInfo whose resume point is {:?}", Some(token(other))),
    }
}

/// The function a call expression calls, for naming the record of its outputs.
fn call_name(e: &Expr) -> String {
    match &e.kind {
        ExprKind::Call(n, _, _) | ExprKind::Method(_, n, _) => n.clone(),
        _ => "call".to_string(),
    }
}

/// `base`, or with the first number from 2 that makes it a name nothing else has, which it then
/// takes.
fn fresh(taken: &mut HashSet<String>, base: &str) -> String {
    let mut n = base.to_string();
    let mut i = 2;
    while taken.contains(&n) {
        n = format!("{base}{i}");
        i += 1;
    }
    taken.insert(n.clone());
    n
}

/// A name for one of the compiler's locals, from the name the compiler gave it, which is the
/// node's name and then the pin's. A call's pin is `<function><Pin>`, and its return value just
/// `<function>`: `CallFunc_ReadModOptionValue_ReturnValue_2` is `readModOptionValue`. A macro's
/// temporary is named by its node's comment, so a loop's counter is `loopCounter`, and one with
/// no comment by its type, `tempInt`. Any other node's pin is the node's kind and the pin's name,
/// `dynamicCastAsChoppable`. A user's local keeps its name.
pub fn readable(cooked: &str) -> String {
    let camel = |s: &str| lower_first(&invented(&s.replace('_', " ")));
    let strip_index = |s: &str| -> String {
        match s.rsplit_once('_') {
            Some((head, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => head.to_string(),
            _ => s.to_string(),
        }
    };
    if let Some(rest) = cooked.strip_prefix("CallFunc_") {
        let rest = strip_index(rest);
        let rest = rest.strip_suffix("_ReturnValue").unwrap_or(&rest);
        return camel(rest);
    }
    if let Some(rest) = cooked.strip_prefix("K2Node_") {
        let rest = strip_index(rest);
        return match rest.split_once('_') {
            Some((kind, pin)) => {
                // A bool's pin is named with a b before it, as bSuccess, which it is not read as.
                let pin = match pin.strip_prefix('b') {
                    Some(p) if p.starts_with(|c: char| c.is_ascii_uppercase()) => p,
                    _ => pin,
                };
                camel(&format!("{kind} {pin}"))
            }
            None => camel(&rest),
        };
    }
    if let Some(name) = super::loom_built::local_name(cooked) {
        return name;
    }
    if let Some(rest) = cooked.strip_prefix("Temp_") {
        let rest = strip_index(rest);
        let rest = rest.strip_suffix("_Variable").unwrap_or(&rest);
        // The type, then the node's comment if it has one: Temp_int_Loop_Counter.
        return match rest.split_once('_') {
            Some((_, comment)) => camel(comment),
            None => camel(&format!("temp {rest}")),
        };
    }
    cooked.to_string()
}

pub fn lower_first(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(f) => f.to_lowercase().chain(c).collect(),
        None => String::new(),
    }
}

/// A quaternion's pitch, yaw and roll in degrees, as `FQuat::Rotator` gives them.
pub(super) fn rotator_of(x: f64, y: f64, z: f64, w: f64) -> (f64, f64, f64) {
    const SINGULARITY: f64 = 0.4999995;
    let singularity = z * x - w * y;
    let yaw = (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z)).to_degrees();
    // An angle in (-180, 180], as `FRotator::NormalizeAxis` gives it.
    let normalized = |a: f64| {
        let a = a.rem_euclid(360.0);
        if a > 180.0 { a - 360.0 } else { a }
    };
    if singularity < -SINGULARITY {
        (-90.0, yaw, normalized(-yaw - 2.0 * x.atan2(w).to_degrees()))
    } else if singularity > SINGULARITY {
        (90.0, yaw, normalized(yaw - 2.0 * x.atan2(w).to_degrees()))
    } else {
        let pitch = (2.0 * singularity).asin().to_degrees();
        let roll = (-2.0 * (w * x + y * z)).atan2(1.0 - 2.0 * (x * x + y * y)).to_degrees();
        (pitch, yaw, roll)
    }
}

/// A member's name as its class spells it. The engine compares names without case, so a cook may
/// spell a member as a Blueprint first named it, `context` for the game's `Context`, and the
/// property the input gives with it has the class's spelling.
pub(super) fn member_name(variable: &loom_cooked::Variable) -> String {
    match &variable.property {
        Some(p) if p.name != variable.name && p.name.eq_ignore_ascii_case(&variable.name) => p.name.clone(),
        _ => variable.name.clone(),
    }
}
