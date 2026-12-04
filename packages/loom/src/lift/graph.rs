//! A Blueprint's graphs read straight from its bytecode, as the editor's nodes that compiled to it,
//! without going through a source.
//!
//! The bytecode keeps what a source loses. Each impure node is one statement, at its own offset,
//! and its exec wires are the fall-through and the jumps between them. A pure node's value is in a
//! temporary named after the node and its pin, `CallFunc_<Function>_<Pin>`, set again before each
//! node that reads it, so every read of one temporary is a wire from one node. The event graph is
//! one function, entered at an offset for each event. So the graph is built by offset: a node per
//! statement, and a node per temporary.

use std::collections::HashMap;

use anyhow::{bail, Context, Result};
use loom_cooked::{Expr as Cooked, Statement};

use super::input::{object_name, split_function, Prop, PropTy};
use super::program::{Blueprint, Callee, Dir, Program};
use crate::ops::{Local, NodeKind, Op, Param, PinRef, Scope, Type};

/// The editor's Branch node.
const BRANCH: &str = "/Script/BlueprintGraph.K2Node_IfThenElse";
/// Its Sequence node, which runs each of its then pins in turn.
const SEQUENCE: &str = "/Script/BlueprintGraph.K2Node_ExecutionSequence";
/// Its Make Array node.
const MAKE_ARRAY: &str = "/Script/BlueprintGraph.K2Node_MakeArray";

/// A macro's node, and StandardMacros' For Each Loop.
const MACRO_INSTANCE: &str = "/Script/BlueprintGraph.K2Node_MacroInstance";
const STANDARD_MACROS: &str = "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros";
const FOR_EACH: &str = "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:ForEachLoop";
const FOR_EACH_WITH_BREAK: &str = "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:ForEachLoopWithBreak";

/// A For Each Loop's expansion, as the bytecode holds it.
struct ForEach {
    counter: String,
    index: String,
    /// For Each Loop With Break's: whether its Break was hit.
    hit: Option<String>,
    array: Cooked,
    body: u32,
    /// Where With Break's check jumps when the loop is done.
    completed: Option<u32>,
}

/// A node of an editor class with nothing set on it.
fn generic(class: &str) -> NodeKind {
    NodeKind::Generic { class: class.into(), finish: None, properties: Default::default(), reshape: Vec::new() }
}

/// A Blueprint's graphs drawn from its bytecode: their ops, and each function's own locals, which
/// its "function" op declares.
pub struct Drawn {
    pub ops: Vec<Op>,
    pub locals: HashMap<String, Vec<Local>>,
}

/// The graphs of a Blueprint, as ops: the event graph's events and what each runs, and each
/// function's graph from its entry. Each graph named is one the ops before them declared: the
/// event graph, and each function by its cooked name.
pub fn graphs(program: &Program, bp: &Blueprint) -> Result<Drawn> {
    let mut ops = Vec::new();
    let mut locals = HashMap::new();
    let functions = bp.source.functions.iter().filter(|f| f.bytecode.is_some());
    let ubergraph = functions.clone().find(|f| f.name.starts_with("ExecuteUbergraph_"));
    if let Some(graph) = ubergraph {
        let mut g = Graph::new(program, bp, "EventGraph", graph.bytecode.as_deref().unwrap_or_default(), &graph.properties);
        let bindings = super::program::bound_stubs(&bp.source)?;
        // A bound event's stub is drawn from its binding, below.
        let mut stubs: Vec<_> = bp.functions.iter().filter(|(cooked, _)| !bindings.iter().any(|b| b.function == **cooked)).filter_map(|(cooked, f)| f.stub.as_ref().map(|s| (cooked, f, s))).collect();
        stubs.sort_by_key(|(_, _, s)| s.entry);
        for (cooked, f, stub) in stubs {
            g.event(cooked, f, stub).with_context(|| format!("event {cooked}"))?;
        }
        for b in &bindings {
            let f = bp.source.functions.iter().find(|f| f.name == b.function).with_context(|| format!("{}, which {}'s {} calls, and the class does not have", b.function, b.component, b.dispatcher))?;
            g.bound_event(f, b).with_context(|| format!("event {}.{}", b.component, b.dispatcher))?;
        }
        g.finish();
        ops.extend(g.ops);
    }
    for f in functions {
        let stub = bp.functions.get(&f.name).is_some_and(|f| f.stub.is_some());
        let bound = super::program::bound_stubs(&bp.source)?.iter().any(|b| b.function == f.name);
        if f.name.starts_with("ExecuteUbergraph_") || bound || f.name.ends_with("__DelegateSignature") || stub {
            continue;
        }
        let mut g = Graph::new(program, bp, &f.name, f.bytecode.as_deref().unwrap_or_default(), &f.properties);
        g.function(&f.name).with_context(|| format!("function {}", f.name))?;
        let mut own = Vec::new();
        for p in f.properties.iter().filter(|p| p.param.is_none() && !is_temp(&p.name) && !g.macro_locals.contains(&p.name)) {
            let prop = Prop::of(p).with_context(|| format!("function {}'s local {}", f.name, p.name))?;
            own.push(Local { name: local_name(&p.name), ty: op_type(&prop.ty)?, default: None });
        }
        locals.insert(f.name.clone(), own);
        g.finish();
        ops.extend(g.ops);
    }
    Ok(Drawn { ops, locals })
}

/// Whether a variable is one the compiler made for a node's pin. A macro's own locals, `Temp_`,
/// are not: they hold what the macro keeps between its nodes, and are drawn as locals.
fn is_temp(name: &str) -> bool {
    name.starts_with("CallFunc_") || name.starts_with("K2Node_")
}

/// Where a value comes from: a node's output pin, or text written on the pin it goes to.
enum Source {
    Pin(PinRef),
    Literal(String),
    /// Nothing to wire or write, as an unwired object pin is none.
    Nothing,
    /// This object, which a target's self pin takes by itself and any other pin from a Self node.
    SelfObject,
}

struct Graph<'a> {
    program: &'a Program<'a>,
    bp: &'a Blueprint,
    name: String,
    code: &'a [Statement],
    at: HashMap<u32, usize>,
    /// The node and its exec input that each offset's statement became.
    execs: HashMap<u32, Option<PinRef>>,
    /// The statements that make no node whose next node is being found, such as a loop's first,
    /// which a jump back reaches before it is known.
    resolving: std::collections::HashSet<u32>,
    /// What waits on one of those: a wire from a pin, or another such statement that goes on to it.
    waiting: Vec<(PinRef, u32)>,
    passes: HashMap<u32, u32>,
    /// The pin each temporary holds the value of.
    temps: HashMap<String, PinRef>,
    /// Each parameter of the graph's events, by the temporary the stub copies it into.
    event_pins: HashMap<String, PinRef>,
    /// The parameters of a function, read from its entry node.
    params: Vec<String>,
    /// Its outputs and its return value, which its result node gives back.
    outs: Vec<String>,
    /// The pin a node gives its value on, where it is not "ReturnValue".
    results: HashMap<String, String>,
    /// The cast nodes, which also give whether the cast found its class.
    casts: Vec<String>,
    /// What waits for a node's output to be wired: a Make Array's items, which its wire types.
    pending: HashMap<String, Vec<Op>>,
    /// The locals of the macros drawn as their nodes, which the function need not declare.
    macro_locals: Vec<String>,
    /// Each For Each Loop With Break's hit local, whose set is a wire to that node's Break.
    breaks: HashMap<String, String>,
    /// The temporaries whose nodes are being made, innermost last.
    making: Vec<String>,
    ops: Vec<Op>,
    count: usize,
}

impl<'a> Graph<'a> {
    fn new(program: &'a Program<'a>, bp: &'a Blueprint, name: &str, code: &'a [Statement], properties: &[loom_cooked::Property]) -> Self {
        let at = code.iter().enumerate().map(|(i, s)| (s.at, i)).collect();
        use loom_cooked::Param as P;
        let params = properties.iter().filter(|p| matches!(p.param, Some(P::In | P::Ref))).map(|p| p.name.clone()).collect();
        let outs = properties.iter().filter(|p| matches!(p.param, Some(P::Out | P::Return))).map(|p| p.name.clone()).collect();
        Graph { program, bp, name: name.to_string(), code, at, execs: HashMap::new(), resolving: Default::default(), waiting: Vec::new(), passes: HashMap::new(), temps: HashMap::new(), event_pins: HashMap::new(), params, outs, results: HashMap::new(), casts: Vec::new(), pending: HashMap::new(), macro_locals: Vec::new(), breaks: HashMap::new(), making: Vec::new(), ops: Vec::new(), count: 0 }
    }

    fn node(&mut self, what: &str, kind: NodeKind) -> String {
        self.count += 1;
        let id = format!("{}/{what}{}", self.name, self.count);
        self.ops.push(Op::Node { graph: self.name.clone(), id: id.clone(), kind });
        id
    }

    fn feed(&mut self, from: Source, to: PinRef) {
        match from {
            Source::Pin(from) => {
                let waiting = self.pending.remove(&from.node);
                self.ops.push(Op::Link { from, to });
                self.ops.extend(waiting.into_iter().flatten());
            }
            Source::Literal(value) => self.ops.push(Op::Default { pin: to, value }),
            Source::Nothing => {}
            Source::SelfObject if to.pin == "self" => {}
            Source::SelfObject => {
                let node = self.node("self", generic(crate::nodes::SELF.class));
                self.ops.push(Op::Link { from: pin(&node, "self"), to });
            }
        }
    }

    fn link_exec(&mut self, from: PinRef, at: u32) -> Result<()> {
        if self.resolving.contains(&at) {
            self.waiting.push((from, at));
            return Ok(());
        }
        match self.exec(at)? {
            Some(to) => self.ops.push(Op::Link { from, to }),
            // A statement that goes on to one still being found, as a jump back does.
            None if self.resolving.contains(&at) => self.waiting.push((from, at)),
            None => {}
        }
        Ok(())
    }

    /// An event of the graph, with a wire from it to the statement it enters at.
    fn event(&mut self, cooked: &str, f: &super::program::Function, stub: &super::program::Stub) -> Result<()> {
        // An event of a native class the parent derives from, through any Blueprints between.
        let native = self.program.native_ancestor(&self.bp.parent);
        let node = match self.program.db.event(&native, cooked) {
            Ok(event) => self.node("event", NodeKind::Event { event: cooked.to_string(), class: event.owner }),
            _ => {
                let mut params = Vec::new();
                for p in &f.params {
                    params.push(Param { name: p.cooked.clone(), ty: op_type(&p.ty)?, by_ref: p.dir == Dir::Ref, constant: p.constant, default: None });
                }
                self.node("event", NodeKind::CustomEvent { name: cooked.to_string(), params })
            }
        };
        for (temp, param) in &stub.copies {
            self.event_pins.insert(temp.clone(), pin(&node, param));
        }
        self.link_exec(pin(&node, "then"), stub.entry as u32)
    }

    /// A function's graph, from its entry node.
    fn function(&mut self, name: &str) -> Result<()> {
        let entry = format!("{name}/entry");
        self.ops.push(Op::Node { graph: name.to_string(), id: entry.clone(), kind: NodeKind::Entry });
        for p in self.params.clone() {
            self.event_pins.insert(p.clone(), pin(&entry, &p));
        }
        let first = self.code.first().map(|s| s.at).unwrap_or_default();
        self.link_exec(pin(&entry, "then"), first)
    }

    /// The exec input of the node the statement at an offset is, made the first time it is asked
    /// for, or none when it ends the thread.
    fn exec(&mut self, at: u32) -> Result<Option<PinRef>> {
        if let Some(done) = self.execs.get(&at) {
            return Ok(done.clone());
        }
        let Some(&i) = self.at.get(&at) else { bail!("a jump to {at}, where no statement starts") };
        let next = self.code.get(i + 1).map(|s| s.at);
        let stmt = &self.code[i].expr;
        // A statement that makes no node, such as a pure node's value into its temporary, goes
        // on to the next.
        let made = match stmt {
            Cooked::Return | Cooked::EndOfScript | Cooked::PopExecutionFlow => None,
            Cooked::Nothing | Cooked::ComputedJump { .. } => return self.after(at, next),
            Cooked::Jump { to } => return self.pass(at, *to),
            Cooked::JumpIfNot { condition, to } => {
                let node = self.node("branch", generic(BRANCH));
                self.execs.insert(at, Some(pin(&node, "execute")));
                let cond = self.value(condition)?;
                self.feed(cond, pin(&node, "Condition"));
                if let Some(next) = next {
                    self.link_exec(pin(&node, "then"), next)?;
                }
                self.link_exec(pin(&node, "else"), *to)?;
                return Ok(Some(pin(&node, "execute")));
            }
            Cooked::Let { variable, value } if matches!(value.as_ref(), Cooked::DynamicCast { .. }) && self.impure_cast(i).is_some() => {
                let (fail, then) = self.impure_cast(i).expect("checked");
                let (temp, value) = (self.temp(variable).expect("a cast's temporary").to_string(), value.as_ref().clone());
                return self.cast_node(at, &temp, &value, then, fail);
            }
            Cooked::Let { variable, value } if self.temp(variable).is_some() && !self.impure(value) => {
                // A pure node's value, which its readers wire from the node itself.
                return self.after(at, next);
            }
            Cooked::BindDelegate { .. } | Cooked::SetArray { .. } => return self.after(at, next),
            // A field of a Make Struct node's struct, which its readers wire from the node.
            Cooked::Let { variable, .. } if matches!(variable.as_ref(), Cooked::StructMember { value, .. } if self.temp(value).is_some()) => return self.after(at, next),
            // A For Each Loop, whose Completed the compiler pushes before it starts the loop.
            Cooked::PushExecutionFlow { to } if self.for_each_at(next).is_some() => {
                let completed = *to;
                return self.for_each(at, next.expect("checked"), Some(completed));
            }
            Cooked::Let { .. } if self.for_each_at(Some(at)).is_some() => return self.for_each(at, at, None),
            // A wire into a For Each Loop With Break's Break.
            Cooked::Let { variable, value } if matches!(value.as_ref(), Cooked::Bool { value: true }) && matches!(variable.as_ref(), Cooked::Local { variable } if self.breaks.contains_key(&variable.name)) => {
                let Cooked::Local { variable } = variable.as_ref() else { unreachable!() };
                let node = self.breaks[&variable.name].clone();
                self.execs.insert(at, Some(pin(&node, "Break")));
                return Ok(Some(pin(&node, "Break")));
            }
            Cooked::PushExecutionFlow { .. } => return self.sequence(at),
            // A Branch whose false pin goes nowhere, which ends the thread.
            Cooked::PopExecutionFlowIfNot { condition } => {
                let node = self.node("branch", generic(BRANCH));
                self.execs.insert(at, Some(pin(&node, "execute")));
                let cond = self.value(condition)?;
                self.feed(cond, pin(&node, "Condition"));
                if let Some(next) = next {
                    self.link_exec(pin(&node, "then"), next)?;
                }
                return Ok(Some(pin(&node, "execute")));
            }
            Cooked::Let { variable, .. } if self.out_param(variable).is_some() => return self.result(at),
            Cooked::Let { variable, value } => Some(self.set(variable, value)?),
            Cooked::AddMulticastDelegate { dispatcher, delegate } => Some(self.bind(dispatcher, delegate)?),
            // A pure call that gives only outputs, which its readers wire from the node itself.
            _ if is_call(stmt) && self.pure_call(stmt) => return self.after(at, next),
            // A latent call, which goes on where its LatentActionInfo says the event graph resumes.
            _ if is_call(stmt) && latent_info(stmt).is_some() => {
                let resume = super::bytecode::latent_resume(latent_info(stmt).expect("checked"))?;
                let node = self.call(stmt, None)?;
                self.execs.insert(at, Some(pin(&node, "execute")));
                self.link_exec(pin(&node, "then"), u32::try_from(resume)?)?;
                return Ok(Some(pin(&node, "execute")));
            }
            _ if is_call(stmt) => Some(self.call(stmt, None)?),
            other => bail!("{} as a statement is not drawn yet", super::bytecode::token(other)),
        };
        let Some(node) = made else {
            self.execs.insert(at, None);
            return Ok(None);
        };
        self.execs.insert(at, Some(pin(&node, "execute")));
        if let Some(next) = next {
            self.link_exec(pin(&node, "then"), next)?;
        }
        Ok(Some(pin(&node, "execute")))
    }

    fn after(&mut self, at: u32, next: Option<u32>) -> Result<Option<PinRef>> {
        match next {
            Some(next) => self.pass(at, next),
            None => {
                self.execs.insert(at, None);
                Ok(None)
            }
        }
    }

    /// A statement that makes no node, which goes on to the node of the statement at `to`.
    fn pass(&mut self, at: u32, to: u32) -> Result<Option<PinRef>> {
        if self.resolving.contains(&to) {
            self.passes.insert(at, to);
            self.resolving.insert(at);
            return Ok(None);
        }
        self.resolving.insert(at);
        let target = self.exec(to)?;
        self.resolving.remove(&at);
        if self.passes.contains_key(&at) {
            return Ok(None);
        }
        self.execs.insert(at, target.clone());
        Ok(target)
    }

    /// The wires a jump back left waiting, once every node is made.
    fn finish(&mut self) {
        let resolve = |execs: &HashMap<u32, Option<PinRef>>, passes: &HashMap<u32, u32>, mut at: u32| {
            for _ in 0..=passes.len() {
                if let Some(Some(to)) = execs.get(&at) {
                    return Some(to.clone());
                }
                at = *passes.get(&at)?;
            }
            None
        };
        for (from, at) in std::mem::take(&mut self.waiting) {
            if let Some(to) = resolve(&self.execs, &self.passes, at) {
                self.ops.push(Op::Link { from, to });
            }
        }
    }

    /// The temporary a variable is, when it is one the compiler made for a node's pin.
    fn temp<'v>(&self, v: &'v Cooked) -> Option<&'v str> {
        let (Cooked::Local { variable } | Cooked::LocalOut { variable }) = v else { return None };
        let n = variable.name.as_str();
        is_temp(n).then_some(n)
    }

    /// Whether an expression is an impure node's, which the exec wires order.
    fn impure(&self, v: &Cooked) -> bool {
        is_call(v) && !self.pure_call(v)
    }

    fn pure_call(&self, v: &Cooked) -> bool {
        match self.callee(v, None) {
            Ok((_, _, Callee::Native(sig))) => sig.pure,
            Ok((_, _, Callee::Lifted(f))) => f.pure,
            Err(_) => false,
        }
    }

    /// A Set node, or an impure call whose value the compiler keeps in a temporary.
    fn set(&mut self, variable: &Cooked, value: &Cooked) -> Result<String> {
        if let Some(temp) = self.temp(variable) {
            let temp = temp.to_string();
            let node = self.call(value, None)?;
            let out = self.returned(&node);
            self.temps.insert(temp, out);
            return Ok(node);
        }
        let (var, scope, class, target) = match variable {
            Cooked::Instance { variable } => (variable.name.clone(), self.scope_of(&variable.owner), self.class_of_owner(&variable.owner), None),
            // Set Members in Struct, on a struct where it lies.
            Cooked::StructMember { variable: field, value: of } => {
                let node = self.node("set", NodeKind::SetFields { r#struct: field.owner.clone(), fields: vec![field.name.clone()] });
                let target = self.value(of)?;
                self.feed(target, pin(&node, "StructRef"));
                let value = self.value(value)?;
                self.feed(value, pin(&node, &field.name));
                return Ok(node);
            }
            Cooked::Local { variable } | Cooked::LocalOut { variable } => {
                if self.name == "EventGraph" {
                    bail!("a set of the event graph's own {}, which no node of the event graph draws yet", variable.name);
                }
                (local_name(&variable.name), Scope::Local, None, None)
            }
            Cooked::Context { object, member, .. } => match member.as_ref() {
                Cooked::Instance { variable } => (variable.name.clone(), Scope::External, Some(variable.owner.clone()), Some(self.value(object)?)),
                other => bail!("a set of {} through an object", super::bytecode::token(other)),
            },
            other => bail!("a set of {}", super::bytecode::token(other)),
        };
        let node = self.node("set", NodeKind::Set { var: var.clone(), scope, class });
        if let Some(target) = target {
            self.feed(target, pin(&node, "self"));
        }
        let value = self.value(value)?;
        self.feed(value, pin(&node, &var));
        Ok(node)
    }

    fn scope_of(&self, owner: &str) -> Scope {
        if owner == self.bp.class { Scope::SelfMember } else { Scope::Inherited }
    }

    fn class_of_owner(&self, owner: &str) -> Option<String> {
        (owner != self.bp.class).then(|| owner.to_string())
    }

    /// Bind Event: the dispatcher's object on its self pin, and the delegate the bind made.
    fn bind(&mut self, dispatcher: &Cooked, delegate: &Cooked) -> Result<String> {
        let Cooked::Context { object, member, .. } = dispatcher else { bail!("a bind to a dispatcher of its own") };
        let Cooked::Instance { variable } = member.as_ref() else { bail!("a bind to {}", super::bytecode::token(member)) };
        let node = self.node("bind", NodeKind::AddDelegate { class: Some(variable.owner.clone()), dispatcher: variable.name.clone() });
        let target = self.value(object)?;
        self.feed(target, pin(&node, "self"));
        let made = self.value(delegate)?;
        self.feed(made, pin(&node, "Delegate"));
        Ok(node)
    }

    /// Where a value read comes from: a temporary's node, an event's pin, a variable's Get node,
    /// a pure call's node, or text on the pin.
    fn value(&mut self, v: &Cooked) -> Result<Source> {
        if let Some(name) = self.temp(v) {
            if let Some(p) = self.temps.get(name).or_else(|| self.event_pins.get(name)) {
                return Ok(Source::Pin(p.clone()));
            }
            return self.temp_node(name);
        }
        Ok(match v {
            Cooked::Local { variable } | Cooked::LocalOut { variable } => match self.event_pins.get(&variable.name) {
                Some(p) => Source::Pin(p.clone()),
                // The event graph has no locals: what a person placed there holds its values on pins.
                None if self.name == "EventGraph" => bail!("a read of the event graph's own {}, which no node of the event graph draws yet", variable.name),
                None => {
                    let name = local_name(&variable.name);
                    let node = self.node("get", NodeKind::Get { var: name.clone(), scope: Scope::Local, class: None });
                    Source::Pin(pin(&node, &name))
                }
            },
            Cooked::Instance { variable } => {
                let (scope, class) = (self.scope_of(&variable.owner), self.class_of_owner(&variable.owner));
                let node = self.node("get", NodeKind::Get { var: variable.name.clone(), scope, class });
                Source::Pin(pin(&node, &variable.name))
            }
            Cooked::Context { object, member, .. } if matches!(member.as_ref(), Cooked::Instance { .. }) => {
                let Cooked::Instance { variable } = member.as_ref() else { unreachable!() };
                let node = self.node("get", NodeKind::Get { var: variable.name.clone(), scope: Scope::External, class: Some(variable.owner.clone()) });
                let target = self.value(object)?;
                self.feed(target, pin(&node, "self"));
                Source::Pin(pin(&node, &variable.name))
            }
            // A field read: a Break node, or the struct's own break function's.
            Cooked::StructMember { variable, value } => {
                let path = variable.owner.clone();
                let field = variable.name.clone();
                let node = match self.program.db.native_break(&path) {
                    Some((class, function)) => {
                        let node = self.node("break", NodeKind::Call { function: format!("{class}:{function}") });
                        let params = self.program.db.compiled_signature(&class, &function).with_context(|| format!("no {class}:{function}"))?;
                        let input = params.params.iter().find(|p| p.dir == "in" && !p.hidden).map(|p| p.name.clone()).with_context(|| format!("{function} takes nothing"))?;
                        let of = self.value(value)?;
                        self.feed(of, pin(&node, &input));
                        node
                    }
                    None => {
                        let node = self.node("break", NodeKind::Break { r#struct: path.clone() });
                        let of = self.value(value)?;
                        self.feed(of, pin(&node, super::program::short(&path)));
                        node
                    }
                };
                Source::Pin(pin(&node, &field))
            }
            // Whether a cast found its class, which the cast node gives on its own pin.
            // A conversion the editor makes itself, between the pins it links, but for whether a
            // cast found its class, which the cast node gives on its own pin.
            Cooked::Cast { conversion, value } => match self.value(value)? {
                Source::Pin(p) if *conversion == loom_cooked::Conversion::ObjectToBool && self.casts.contains(&p.node) => Source::Pin(pin(&p.node, "bSuccess")),
                other => other,
            },
            Cooked::DynamicCast { class, value } => {
                let made = &crate::nodes::CAST;
                let node = self.node("cast", made.make(&[("TargetType", class.clone())], &[]).kind());
                self.casts.push(node.clone());
                let object = self.value(value)?;
                self.feed(object, pin(&node, made.pin("Object")));
                Source::Pin(pin(&node, made.pin("Result")))
            }
            Cooked::SelfObject => Source::SelfObject,
            Cooked::Int { value } => Source::Literal(value.to_string()),
            Cooked::Byte { value } => Source::Literal(value.to_string()),
            Cooked::Float { value } => Source::Literal(value.to_string()),
            Cooked::Bool { value } | Cooked::BitField { value } => Source::Literal(value.to_string()),
            Cooked::String { value } | Cooked::Name { value } => Source::Literal(value.clone()),
            Cooked::Text { value } => Source::Literal(text_literal(value)),
            Cooked::Object { path } => Source::Literal(path.clone()),
            // A vector, rotator or transform on its pin, as the pin's default writes it: its numbers
            // between commas, and a transform's translation, rotation and scale between bars.
            Cooked::Transform { rotation, translation, scale } => {
                let [x, y, z, w] = rotation.map(f64::from);
                let (pitch, yaw, roll) = rotator_of(x, y, z, w);
                let [tx, ty, tz] = translation;
                let [sx, sy, sz] = scale;
                Source::Literal(format!("{tx},{ty},{tz}|{pitch},{yaw},{roll}|{sx},{sy},{sz}"))
            }
            Cooked::Vector { x, y, z } => Source::Literal(format!("{x},{y},{z}")),
            Cooked::Rotator { pitch, yaw, roll } => Source::Literal(format!("{pitch},{yaw},{roll}")),
            Cooked::NoObject | Cooked::NoInterface => Source::Nothing,
            // A key on a pin is its name, which is all Unreal reads of one in text.
            Cooked::StructConst { structure, fields } if structure == "/Script/InputCore.Key" => match fields.as_slice() {
                [Cooked::Name { value }] => Source::Literal(value.clone()),
                _ => bail!("a key with {} values", fields.len()),
            },
            Cooked::StructConst { structure, fields } => Source::Literal(self.struct_text(structure, fields)?),
            _ if is_call(v) => {
                let node = self.call(v, None)?;
                Source::Pin(self.returned(&node))
            }
            other => bail!("{} as a value is not drawn yet", super::bytecode::token(other)),
        })
    }

    /// The node a temporary holds the value of, made from the statement that sets it: a pure
    /// node, made once however often it is read, or a delegate the graph binds.
    fn temp_node(&mut self, name: &str) -> Result<Source> {
        // A temporary whose value reads itself, through others, is a loop no node draws.
        if self.making.iter().any(|m| m == name) {
            bail!("{name}, whose value reads itself");
        }
        self.making.push(name.to_string());
        let made = self.make_temp(name);
        self.making.pop();
        made
    }

    fn make_temp(&mut self, name: &str) -> Result<Source> {
        // A Make Struct node, whose struct the compiler fills field by field before each read.
        let fields: Vec<(String, String, Cooked)> = self.code.iter().filter_map(|s| match &s.expr {
            Cooked::Let { variable, value } => match variable.as_ref() {
                Cooked::StructMember { variable: field, value: of } if self.temp(of) == Some(name) => Some((field.owner.clone(), field.name.clone(), value.as_ref().clone())),
                _ => None,
            },
            _ => None,
        }).collect();
        if let Some((structure, ..)) = fields.first() {
            let structure = structure.clone();
            let node = self.node("make", NodeKind::Make { r#struct: structure.clone() });
            let mut seen = Vec::new();
            for (_, field, value) in &fields {
                // The fields are set again before each read, the same each time.
                if seen.contains(field) {
                    continue;
                }
                seen.push(field.clone());
                let value = self.value(value)?;
                self.feed(value, pin(&node, field));
            }
            let out = pin(&node, super::program::short(&structure));
            self.temps.insert(name.to_string(), out.clone());
            return Ok(Source::Pin(out));
        }
        let bound = self.code.iter().find_map(|s| match &s.expr {
            Cooked::BindDelegate { delegate, function, .. } if self.temp(delegate) == Some(name) => Some(function.clone()),
            _ => None,
        });
        if let Some(function) = bound {
            // A Create Event node, which the compiler binds in place when the graph runs.
            let node = self.node("delegate", NodeKind::Delegate { function });
            let out = pin(&node, "OutputDelegate");
            self.temps.insert(name.to_string(), out.clone());
            return Ok(Source::Pin(out));
        }
        let made = self.code.iter().find_map(|s| match &s.expr {
            Cooked::SetArray { array, items } if self.temp(array) == Some(name) => Some(items.clone()),
            _ => None,
        });
        if let Some(items) = made {
            // A Make Array node, which the compiler fills its array from before each read.
            // Its items are given once its array is wired, which tells the node their type.
            let node = self.node("array", generic(MAKE_ARRAY));
            let mut ops = std::mem::take(&mut self.ops);
            for (i, item) in items.iter().enumerate() {
                let value = self.value(item)?;
                self.feed(value, pin(&node, &format!("[{i}]")));
            }
            std::mem::swap(&mut ops, &mut self.ops);
            // The nodes the items read are made now; only their wires and values wait.
            let (wait, made): (Vec<Op>, Vec<Op>) = ops.into_iter().partition(|op| matches!(op, Op::Link { to, .. } | Op::Default { pin: to, .. } if to.node == node));
            self.ops.extend(made);
            self.pending.insert(node.clone(), wait);
            let out = pin(&node, "Array");
            self.temps.insert(name.to_string(), out.clone());
            return Ok(Source::Pin(out));
        }
        let set = self.code.iter().find_map(|s| match &s.expr {
            Cooked::Let { variable, value } if self.temp(variable) == Some(name) => Some(value.as_ref().clone()),
            _ => None,
        });
        let Some(value) = set else {
            // An output of a pure call, which the call's statement gives as an out argument.
            let call = self.code.iter().find_map(|s| {
                let (target, call) = match &s.expr {
                    Cooked::Let { variable, value } if is_call(value) => (self.temp(variable).map(String::from), value.as_ref()),
                    other if is_call(other) => (None, other),
                    _ => return None,
                };
                gives_out(call, name).then(|| (target, call.clone()))
            });
            let Some((target, call)) = call else { bail!("{name}, which nothing in the graph sets") };
            let node = self.call(&call, None)?;
            if let Some(target) = target {
                let out = self.returned(&node);
                self.temps.insert(target, out);
            }
            return match self.temps.get(name) {
                Some(p) => Ok(Source::Pin(p.clone())),
                None => bail!("{name}, which its call does not give"),
            };
        };
        if !is_call(&value) {
            let made = self.value(&value)?;
            if let Source::Pin(p) = &made {
                self.temps.insert(name.to_string(), p.clone());
            }
            return Ok(made);
        }
        let node = self.call(&value, None)?;
        let out = self.returned(&node);
        self.temps.insert(name.to_string(), out.clone());
        Ok(Source::Pin(out))
    }

    /// The function a call reaches: the path a call node names it by, whether it is static, and
    /// its signature.
    fn callee(&self, v: &Cooked, object: Option<&Cooked>) -> Result<(String, bool, Callee)> {
        match v {
            Cooked::Context { object, member, .. } => self.callee(member, Some(object)),
            Cooked::Call { function, .. } => {
                let (class, name) = split_function(function)?;
                let (_, callee) = self.program.function(class, name).with_context(|| format!("no function {function}"))?;
                let on_self = class == self.bp.class;
                let is_static = match &callee {
                    Callee::Native(sig) => sig.is_static,
                    Callee::Lifted(f) => f.is_static,
                };
                Ok((if on_self { format!("self:{name}") } else { function.clone() }, is_static, callee))
            }
            Cooked::VirtualCall { function, .. } => {
                let class = match object {
                    None | Some(Cooked::SelfObject) => self.bp.class.clone(),
                    Some(o) => self.class_of(o).with_context(|| format!("a call of {function} on an object of a class not told"))?,
                };
                let (owner, callee) = self.program.function(&class, function).with_context(|| format!("no function {function} on {class}"))?;
                let own = self.bp.class == owner && object.is_none_or(|o| matches!(o, Cooked::SelfObject));
                Ok((if own { format!("self:{function}") } else { format!("{owner}:{function}") }, false, callee))
            }
            other => bail!("{} as a call", super::bytecode::token(other)),
        }
    }

    fn class_of(&self, v: &Cooked) -> Option<String> {
        match v {
            Cooked::SelfObject => Some(self.bp.class.clone()),
            Cooked::Local { variable } | Cooked::LocalOut { variable } | Cooked::Instance { variable } | Cooked::Default { variable } => {
                let p = Prop::of(variable.property.as_ref()?).ok()?;
                match p.ty {
                    super::input::PropTy::Object(c) | super::input::PropTy::Interface(c) => Some(c),
                    _ => None,
                }
            }
            Cooked::Context { member, .. } => self.class_of(member),
            Cooked::DynamicCast { class, .. } => Some(class.clone()),
            _ => None,
        }
    }

    /// A call node: its target on the self pin, each argument on its parameter's pin, and each
    /// out argument's temporary its output pin.
    fn call(&mut self, v: &Cooked, object: Option<&Cooked>) -> Result<String> {
        if let Cooked::Context { object, member, .. } = v {
            return self.call(member, Some(object));
        }
        let (function, is_static, callee) = self.callee(v, object)?;
        let args: &[Cooked] = match v {
            Cooked::Call { args, .. } | Cooked::VirtualCall { args, .. } => args,
            _ => &[],
        };
        // Format Text, which compiles to the library's Format, given an array of its arguments.
        if function == "/Script/Engine.KismetTextLibrary:Format" {
            if let [Cooked::Text { value: pattern }, args] = args {
                if let Some(node) = self.format_text(pattern, args)? {
                    return Ok(node);
                }
            }
        }
        // An Add Component node, which calls this with the name of the template it made, and whose
        // template the drawn graph does not make yet.
        if function == "/Script/Engine.Actor:AddComponent" {
            bail!("an Add Component node is not drawn yet");
        }
        // A Spawn Actor node, which compiles to a deferred spawn and its finish.
        if function == "/Script/Engine.GameplayStatics:BeginDeferredActorSpawnFromClass" {
            bail!("a Spawn Actor node is not drawn yet");
        }
        // Create Widget, which compiles to the library's Create, given its class on the node.
        if function == crate::nodes::CREATE_WIDGET.compiles_to {
            if let [_, Cooked::Object { path }, owner] = args {
                let made = &crate::nodes::CREATE_WIDGET_NODE;
                let node = self.node("create", made.make(&[], &[("Class", path.clone())]).kind());
                let owner = self.value(owner)?;
                self.feed(owner, pin(&node, made.pin("OwningPlayer")));
                return Ok(node);
            }
        }
        // Each parameter: its name, whether it is an output, whether the node fills it, and the
        // enum it takes, when it takes one, whose value a pin holds by name.
        let params: Vec<(String, bool, bool, Option<String>)> = match &callee {
            Callee::Native(sig) => sig
                .params
                .iter()
                .filter(|p| p.dir != "return")
                .map(|p| (p.name.clone(), p.dir == "out", p.hidden, p.ty.strip_prefix("enum:").map(String::from)))
                .collect(),
            Callee::Lifted(f) => f
                .params
                .iter()
                .filter(|p| !p.ret)
                .map(|p| (p.cooked.clone(), p.dir == Dir::Out, false, match &p.ty { PropTy::Enum(e) => Some(e.clone()), _ => None }))
                .collect(),
        };
        let node = self.node("call", NodeKind::Call { function });
        if let (Some(o), false) = (object, is_static) {
            if !matches!(o, Cooked::Object { path } if object_name(path).starts_with("Default__")) {
                let target = self.value(o)?;
                self.feed(target, pin(&node, "self"));
            }
        }
        for ((name, out, hidden, enumeration), arg) in params.iter().zip(args) {
            if *out {
                if let Some(temp) = self.temp(arg) {
                    self.temps.insert(temp.to_string(), pin(&node, name));
                }
                continue;
            }
            // The node fills a latent call's LatentActionInfo itself.
            if *hidden || is_latent_info(arg) {
                continue;
            }
            if let (Some(e), Cooked::Byte { value }) = (enumeration, arg) {
                let named = self.enum_value(e, *value)?;
                self.feed(Source::Literal(named), pin(&node, name));
                continue;
            }
            let value = self.value(arg)?;
            self.feed(value, pin(&node, name));
        }
        Ok(node)
    }
}

/// A parameter's type as the ops spell it.
fn op_type(ty: &PropTy) -> Result<Type> {
    let inner = |t: &PropTy| -> Result<Box<Type>> { Ok(Box::new(op_type(t)?)) };
    Ok(match ty {
        PropTy::Bool => Type::Bool,
        PropTy::Byte => bail!("a byte parameter is not drawn yet"),
        PropTy::Int => Type::Int,
        PropTy::Int64 => Type::Int64,
        PropTy::Float => Type::Float,
        PropTy::Float32 => Type::Float32,
        PropTy::Str => Type::String,
        PropTy::Name => Type::Name,
        PropTy::Text => Type::Text,
        PropTy::Object(c) => Type::Object(c.clone()),
        PropTy::Class(c) => Type::Class(c.clone()),
        PropTy::SoftObject(c) => Type::SoftObject(c.clone()),
        PropTy::SoftClass(c) => Type::SoftClass(c.clone()),
        PropTy::Interface(c) => Type::Interface(c.clone()),
        PropTy::Struct(s) => Type::Struct(s.clone()),
        PropTy::Enum(e) => Type::Enum(e.clone()),
        PropTy::Array(t) => Type::Array(inner(t)?),
        PropTy::Set(t) => Type::Set(inner(t)?),
        PropTy::Map(k, v) => Type::Map(inner(k)?, inner(v)?),
        PropTy::Delegate | PropTy::MulticastDelegate => bail!("a delegate parameter is not drawn yet"),
    })
}

impl Graph<'_> {
    /// A struct written out on a pin, as Unreal writes one in text: each field the constant gives,
    /// in the order the struct declares them.
    fn struct_text(&self, structure: &str, values: &[Cooked]) -> Result<String> {
        let fields = self.program.struct_fields(structure)?;
        if fields.len() != values.len() {
            bail!("a {structure} constant with {} values for {} fields", values.len(), fields.len());
        }
        let cooked = match self.program.user_struct(structure) {
            Some(u) => u.fields.iter().map(|(c, _, _)| c.clone()).collect::<Vec<_>>(),
            None => fields.iter().map(|(n, _)| n.clone()).collect(),
        };
        let mut parts = Vec::new();
        for ((name, ty), value) in cooked.iter().zip(&fields).map(|(c, (_, t))| (c, t)).zip(values) {
            parts.push(format!("{name}={}", self.field_text(ty, value)?));
        }
        Ok(format!("({})", parts.join(",")))
    }

    fn field_text(&self, ty: &PropTy, value: &Cooked) -> Result<String> {
        let quoted = |s: &str| format!("\"{}\"", s.replace('\\', "\\\\").replace('"', "\\\""));
        Ok(match (ty, value) {
            (PropTy::Enum(e), Cooked::Byte { value }) => self.enum_value(e, *value)?,
            (_, Cooked::StructConst { structure, fields }) => self.struct_text(structure, fields)?,
            (_, Cooked::Int { value }) => value.to_string(),
            (_, Cooked::Byte { value }) => value.to_string(),
            (_, Cooked::Float { value }) => value.to_string(),
            (_, Cooked::Bool { value } | Cooked::BitField { value }) => if *value { "True".into() } else { "False".into() },
            (_, Cooked::String { value } | Cooked::Name { value }) => quoted(value),
            (_, Cooked::Text { value }) => text_literal(value),
            (_, Cooked::Object { path }) => quoted(path),
            (_, Cooked::NoObject | Cooked::NoInterface) => "None".into(),
            (_, Cooked::Vector { x, y, z }) => format!("(X={x},Y={y},Z={z})"),
            (_, Cooked::Rotator { pitch, yaw, roll }) => format!("(Pitch={pitch},Yaw={yaw},Roll={roll})"),
            (_, other) => bail!("{} in a struct written out is not drawn yet", super::bytecode::token(other)),
        })
    }

    /// The pin a node gives its value on.
    fn returned(&self, node: &str) -> PinRef {
        pin(node, self.results.get(node).map_or("ReturnValue", String::as_str))
    }

    /// A Format Text node, from the arguments its compile made: an array of FormatArgumentData,
    /// each with its name and its value in the field its type says.
    fn format_text(&mut self, pattern: &loom_cooked::TextValue, args: &Cooked) -> Result<Option<String>> {
        let Some(array) = self.temp(args).map(String::from) else { return Ok(None) };
        let items = self.code.iter().find_map(|s| match &s.expr {
            Cooked::SetArray { array: a, items } if self.temp(a) == Some(array.as_str()) => Some(items.clone()),
            _ => None,
        });
        let Some(items) = items else { return Ok(None) };
        let made = &crate::nodes::FORMAT_TEXT;
        let node = self.node("format", made.make(&[], &[("Format", text_literal(pattern))]).kind());
        self.results.insert(node.clone(), made.pin("Result").to_string());
        for item in &items {
            let Some(each) = self.temp(item).map(String::from) else { bail!("a Format Text argument that is not made") };
            let field = |name: &str| self.code.iter().find_map(|s| match &s.expr {
                Cooked::Let { variable, value } => match variable.as_ref() {
                    Cooked::StructMember { variable: f, value: of } if f.name == name && self.temp(of) == Some(each.as_str()) => Some(value.as_ref().clone()),
                    _ => None,
                },
                _ => None,
            });
            let Some(Cooked::String { value: arg }) = field("ArgumentName") else { bail!("a Format Text argument with no name") };
            let kind = match field("ArgumentValueType") {
                Some(Cooked::Byte { value }) => value,
                _ => bail!("a Format Text argument with no type"),
            };
            let slot = match kind {
                0 | 1 => "ArgumentValueInt",
                2 => "ArgumentValueFloat",
                3 => "ArgumentValueDouble",
                4 => "ArgumentValue",
                5 => "ArgumentValueGender",
                other => bail!("a Format Text argument of type {other}"),
            };
            let Some(mut value) = field(slot) else { bail!("a Format Text argument with no {slot}") };
            // The compiler widens an int to the field's int64, which the node's pin takes as it is.
            if let Some(temp) = self.temp(&value).map(String::from) {
                if temp.starts_with("CallFunc_Conv_IntToInt64") {
                    let widened = self.code.iter().find_map(|s| match &s.expr {
                        Cooked::Let { variable, value } if self.temp(variable) == Some(temp.as_str()) => match value.as_ref() {
                            Cooked::Call { args, .. } => args.first().cloned(),
                            _ => None,
                        },
                        _ => None,
                    });
                    if let Some(from) = widened {
                        value = from;
                    }
                }
            }
            let value = self.value(&value)?;
            self.feed(value, pin(&node, &made.made_pin(&arg)));
        }
        Ok(Some(node))
    }

    /// An impure cast at the statement at `i`: its value into its temporary, whether it found its
    /// class into another, and a branch on that, which goes on to the next statement, else to
    /// the cast's failed pin's code, or ends there. Gives where each goes.
    fn impure_cast(&self, i: usize) -> Option<(Option<u32>, Option<u32>)> {
        let Cooked::Let { variable, .. } = &self.code.get(i)?.expr else { return None };
        let cast = self.temp(variable)?;
        let Cooked::Let { variable: ok, value } = &self.code.get(i + 1)?.expr else { return None };
        let ok = self.temp(ok)?;
        if !matches!(value.as_ref(), Cooked::Cast { conversion: loom_cooked::Conversion::ObjectToBool, value } if self.temp(value) == Some(cast)) {
            return None;
        }
        let then = self.code.get(i + 3).map(|s| s.at);
        match &self.code.get(i + 2)?.expr {
            Cooked::JumpIfNot { condition, to } if self.temp(condition) == Some(ok) => Some((Some(*to), then)),
            Cooked::PopExecutionFlowIfNot { condition } if self.temp(condition) == Some(ok) => Some((None, then)),
            _ => None,
        }
    }

    /// A cast node with its exec pins, as a person places one.
    fn cast_node(&mut self, at: u32, temp: &str, value: &Cooked, then: Option<u32>, fail: Option<u32>) -> Result<Option<PinRef>> {
        let Cooked::DynamicCast { class, value } = value else { unreachable!("an impure cast is a cast") };
        let mut properties = std::collections::BTreeMap::new();
        properties.insert("TargetType".to_string(), class.clone());
        let node = self.node("cast", NodeKind::Generic { class: crate::nodes::CAST.class.into(), finish: None, properties, reshape: Vec::new() });
        self.execs.insert(at, Some(pin(&node, "execute")));
        self.temps.insert(temp.to_string(), pin(&node, "Result"));
        let object = self.value(value)?;
        self.feed(object, pin(&node, "Object"));
        if let Some(then) = then {
            self.link_exec(pin(&node, "then"), then)?;
        }
        if let Some(fail) = fail {
            self.link_exec(pin(&node, "CastFailed"), fail)?;
        }
        Ok(Some(pin(&node, "execute")))
    }

    /// The For Each Loop that starts at an offset, as StandardMacros' ForEachLoop compiles: its
    /// counter and index set to 0, a check of the counter against the array's length that pops
    /// when it fails, the index set to the counter, the step pushed, and then the loop's body.
    fn for_each_at(&self, at: Option<u32>) -> Option<ForEach> {
        let i = *self.at.get(&at?)?;
        let code = &self.code[i..];
        let local = |e: &Cooked| match e {
            Cooked::Local { variable } => Some(variable.name.clone()),
            _ => None,
        };
        let zero = |s: &Statement, prefix: &str| match &s.expr {
            Cooked::Let { variable, value } if matches!(value.as_ref(), Cooked::Int { value: 0 }) => local(variable).filter(|n| n.starts_with(prefix)),
            _ => None,
        };
        // For Each Loop With Break first clears whether its Break was hit.
        let hit = match &code.first()?.expr {
            Cooked::Let { variable, value } if matches!(value.as_ref(), Cooked::Bool { value: false }) => local(variable).filter(|n| n.starts_with("Temp_bool_True_if_break_was_hit_Variable")),
            _ => None,
        };
        let code = if hit.is_some() { &code[1..] } else { code };
        let counter = zero(code.first()?, "Temp_int_Loop_Counter_Variable")?;
        let index = zero(code.get(1)?, "Temp_int_Array_Index_Variable")?;
        // The check: pure nodes into temporaries, then a pop on its value, or with a Break, a
        // jump to Completed.
        let pop = code.iter().skip(2).position(|s| !matches!(&s.expr, Cooked::Let { variable, .. } if self.temp(variable).is_some()))? + 2;
        let completed = match (&code.get(pop)?.expr, &hit) {
            (Cooked::PopExecutionFlowIfNot { .. }, _) => None,
            (Cooked::JumpIfNot { to, .. }, Some(_)) => Some(*to),
            _ => return None,
        };
        let (array_length, compared) = code[2..pop].iter().find_map(|s| match &s.expr {
            Cooked::Let { value, .. } => match value.as_ref() {
                Cooked::Call { function, args } if function.ends_with(":Less_IntInt") => match args.as_slice() {
                    [a, b] if local(a).as_deref() == Some(counter.as_str()) => Some((self.temp(b)?.to_string(), a.clone())),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })?;
        let _ = compared;
        let array = code[2..pop].iter().find_map(|s| match &s.expr {
            Cooked::Let { variable, value } if self.temp(variable) == Some(array_length.as_str()) => match value.as_ref() {
                Cooked::Context { member, .. } => match member.as_ref() {
                    Cooked::Call { function, args } if function.ends_with(":Array_Length") => args.first().cloned(),
                    _ => None,
                },
                _ => None,
            },
            _ => None,
        })?;
        let set_index = code.get(pop + 1)?;
        let Cooked::Let { variable, value } = &set_index.expr else { return None };
        if local(variable).as_deref() != Some(index.as_str()) || local(value).as_deref() != Some(counter.as_str()) {
            return None;
        }
        let Cooked::PushExecutionFlow { .. } = &code.get(pop + 2)?.expr else { return None };
        let body = code.get(pop + 3)?.at;
        Some(ForEach { counter, index, hit, array, body, completed })
    }

    /// A For Each Loop node: its Loop Body the code after the step is pushed, its Array Element
    /// and Array Index the item and index the body reads, and its Completed what the compiler
    /// pushed before it.
    fn for_each(&mut self, at: u32, start: u32, completed: Option<u32>) -> Result<Option<PinRef>> {
        let found = self.for_each_at(Some(start)).expect("a For Each Loop starts here");
        let completed = found.completed.or(completed);
        let graph = if found.hit.is_some() { FOR_EACH_WITH_BREAK } else { FOR_EACH };
        let reference = format!("(MacroGraph=\"{graph}\",GraphBlueprint=\"{STANDARD_MACROS}\")");
        let mut properties = std::collections::BTreeMap::new();
        properties.insert("MacroGraphReference".to_string(), reference);
        let node = self.node("foreach", NodeKind::Generic { class: MACRO_INSTANCE.into(), finish: None, properties, reshape: Vec::new() });
        self.execs.insert(at, Some(pin(&node, "Exec")));
        self.execs.insert(start, Some(pin(&node, "Exec")));
        self.macro_locals.extend([found.counter.clone(), found.index.clone()]);
        if let Some(hit) = &found.hit {
            self.macro_locals.push(hit.clone());
            self.breaks.insert(hit.clone(), node.clone());
        }
        let array = self.value(&found.array)?;
        self.feed(array, pin(&node, "Array"));
        // The body reads the index the macro gives, and the item an Array_Get of it gives.
        self.event_pins.insert(found.index.clone(), pin(&node, "Array Index"));
        let index = found.index.clone();
        let items: Vec<String> = self.code.iter().filter_map(|s| {
            let call = match &s.expr {
                Cooked::Context { member, .. } => member.as_ref(),
                other => other,
            };
            match call {
                Cooked::Call { function, args } if function.ends_with(":Array_Get") => match args.as_slice() {
                    [_, Cooked::Local { variable: i }, item] if i.name == index => self.temp(item).map(String::from),
                    _ => None,
                },
                _ => None,
            }
        }).collect();
        for item in items {
            self.temps.insert(item, pin(&node, "Array Element"));
        }
        self.link_exec(pin(&node, "LoopBody"), found.body)?;
        if let Some(completed) = completed {
            self.link_exec(pin(&node, "Completed"), completed)?;
        }
        Ok(Some(pin(&node, "Exec")))
    }

    /// A Sequence: the compiler pushes each of its later pins on the flow stack, the last first,
    /// and runs the first, each thread ending at a pop. A push that only leaves a function, as a
    /// function pushes its return, is the return itself, which no node draws.
    fn sequence(&mut self, at: u32) -> Result<Option<PinRef>> {
        let mut pushed = Vec::new();
        let mut i = self.at[&at];
        while let Some(Cooked::PushExecutionFlow { to }) = self.code.get(i).map(|s| &s.expr) {
            pushed.push(*to);
            i += 1;
        }
        let Some(first) = self.code.get(i).map(|s| s.at) else { bail!("a push at the end of the code") };
        if pushed.iter().all(|&to| self.ends(to)) {
            return self.pass(at, first);
        }
        let node = self.node("sequence", generic(SEQUENCE));
        self.execs.insert(at, Some(pin(&node, "execute")));
        self.link_exec(pin(&node, "then_0"), first)?;
        for (n, to) in pushed.iter().rev().enumerate() {
            self.link_exec(pin(&node, &format!("then_{}", n + 1)), *to)?;
        }
        Ok(Some(pin(&node, "execute")))
    }

    /// Whether the code at an offset does nothing but return.
    fn ends(&self, at: u32) -> bool {
        let Some(&i) = self.at.get(&at) else { return false };
        self.code[i..].iter().map(|s| &s.expr).find(|e| !matches!(e, Cooked::Nothing)).is_none_or(|e| matches!(e, Cooked::Return | Cooked::EndOfScript))
    }

    /// The output a variable is, when it is one of the function's.
    fn out_param<'v>(&self, v: &'v Cooked) -> Option<&'v str> {
        let (Cooked::Local { variable } | Cooked::LocalOut { variable }) = v else { return None };
        self.outs.contains(&variable.name).then_some(variable.name.as_str())
    }

    /// A Return node: the sets of the function's outputs that come before its return, each given
    /// on its pin.
    fn result(&mut self, at: u32) -> Result<Option<PinRef>> {
        let node = self.node("result", NodeKind::Result);
        self.execs.insert(at, Some(pin(&node, "execute")));
        let mut i = self.at[&at];
        while let Some(Cooked::Let { variable, value }) = self.code.get(i).map(|s| &s.expr) {
            let Some(name) = self.out_param(variable) else { break };
            let name = name.to_string();
            let value = self.value(value)?;
            self.feed(value, pin(&node, &name));
            i += 1;
        }
        Ok(Some(pin(&node, "execute")))
    }

    /// An event bound to a dispatcher of one of the Blueprint's widgets or components: its stub
    /// enters the event graph, as the class's binding of the dispatcher to it says.
    fn bound_event(&mut self, f: &loom_cooked::Function, binding: &super::program::ComponentBinding) -> Result<()> {
        let (member, dispatcher) = (&binding.component, binding.dispatcher.as_str());
        let code = f.bytecode.as_deref().unwrap_or_default();
        let entry = code.iter().find_map(|s| match &s.expr {
            Cooked::Call { function, args } if function.ends_with(&format!(":{}", self.bp.source.functions.iter().find(|g| g.name.starts_with("ExecuteUbergraph_"))?.name)) => match args.as_slice() {
                [Cooked::Int { value }] => Some(*value as u32),
                _ => None,
            },
            _ => None,
        });
        let Some(entry) = entry else { bail!("a bound event's stub that does not enter the event graph") };
        let node = self.node("event", NodeKind::BoundEvent { component: member.clone(), dispatcher: dispatcher.to_string() });
        for s in code {
            if let Cooked::LetOnPersistentFrame { variable, value } = &s.expr {
                if let Cooked::Local { variable: param } = value.as_ref() {
                    self.event_pins.insert(variable.name.clone(), pin(&node, &param.name));
                }
            }
        }
        self.link_exec(pin(&node, "then"), entry)
    }

    /// An enum's value by the name a pin holds it by, from its number, which is its place among
    /// the enum's values.
    fn enum_value(&self, enumeration: &str, n: u8) -> Result<String> {
        if let Some(user) = self.program.user_enum(enumeration) {
            return user.values.get(n as usize).map(|(cooked, _)| cooked.clone()).with_context(|| format!("{n}, which {enumeration} has no value for"));
        }
        self.program.db.enum_values(enumeration).get(n as usize).cloned().with_context(|| format!("{n}, which {enumeration} has no value for"))
    }
}

/// A local's name in the drawn graph. A local the compiler named for a node, such as a Local
/// Integer's `Temp_int_Variable`, becomes one of the function's without the `Temp_` no reader may
/// take for the compiler's own, its type kept, as two of different types are otherwise of one name.
fn local_name(name: &str) -> String {
    name.strip_prefix("Temp_").unwrap_or(name).to_string()
}

/// Whether a call passes a temporary as one of its arguments, as it passes an output.
fn gives_out(call: &Cooked, name: &str) -> bool {
    let args = match call {
        Cooked::Context { member, .. } => return gives_out(member, name),
        Cooked::Call { args, .. } | Cooked::VirtualCall { args, .. } => args,
        _ => return false,
    };
    args.iter().any(|a| matches!(a, Cooked::Local { variable } | Cooked::LocalOut { variable } if variable.name == name))
}

fn pin(node: &str, name: &str) -> PinRef {
    PinRef { node: node.to_string(), pin: name.to_string() }
}

fn is_call(v: &Cooked) -> bool {
    match v {
        Cooked::Call { .. } | Cooked::VirtualCall { .. } => true,
        Cooked::Context { member, .. } => is_call(member),
        _ => false,
    }
}

/// A text as the engine writes one: by its namespace and key when it has a key, from its string
/// table, or culture invariant.
fn text_literal(value: &loom_cooked::TextValue) -> String {
    use loom_cooked::{Text, TextValue};
    let q = crate::lower::quoted_text;
    match value {
        TextValue::Text(Text::Localized { source, key: Some(key), namespace }) => format!("NSLOCTEXT({}, {}, {})", q(namespace.as_deref().unwrap_or_default()), q(key), q(source)),
        TextValue::Source(source) | TextValue::Text(Text::Localized { source, key: None, .. }) => format!("INVTEXT({})", q(source)),
        TextValue::Text(Text::Table { table, key }) => format!("LOCTABLE({}, {})", q(table), q(key)),
    }
}

/// A rotation's pitch, yaw and roll in degrees, from its quaternion, as the engine works them out.
pub(super) fn rotator_of(x: f64, y: f64, z: f64, w: f64) -> (f64, f64, f64) {
    let singularity = z * x - w * y;
    let yaw = (2.0 * (w * z + x * y)).atan2(1.0 - 2.0 * (y * y + z * z)).to_degrees();
    let normalize = |a: f64| {
        let a = a.rem_euclid(360.0);
        if a > 180.0 { a - 360.0 } else { a }
    };
    const THRESHOLD: f64 = 0.4999995;
    if singularity < -THRESHOLD {
        (-90.0, yaw, normalize(-yaw - 2.0 * x.atan2(w).to_degrees()))
    } else if singularity > THRESHOLD {
        (90.0, yaw, normalize(yaw - 2.0 * x.atan2(w).to_degrees()))
    } else {
        let pitch = (2.0 * singularity).asin().to_degrees();
        let roll = (-2.0 * (w * x + y * z)).atan2(1.0 - 2.0 * (x * x + y * y)).to_degrees();
        (pitch, yaw, roll)
    }
}

/// Whether a value is a latent call's LatentActionInfo.
fn is_latent_info(v: &Cooked) -> bool {
    matches!(v, Cooked::StructConst { structure, .. } if structure == "/Script/Engine.LatentActionInfo")
}

/// A latent call's LatentActionInfo, which says where the event graph resumes when it is done.
fn latent_info(stmt: &Cooked) -> Option<&Cooked> {
    match stmt {
        Cooked::Context { member, .. } => latent_info(member),
        Cooked::Call { args, .. } | Cooked::VirtualCall { args, .. } => args.iter().find(|a| is_latent_info(a)),
        _ => None,
    }
}
