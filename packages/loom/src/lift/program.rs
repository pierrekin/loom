//! Everything the lifted packages declare, read before any of them is lifted, so each can name
//! and call the others: their Blueprints' functions, structs and enums.

use std::cell::RefCell;
use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use serde::Deserialize;
use serde_json::Value;

use loom_cooked::{Asset, Expr as Cooked, Values};

use super::input::{field_name, split_function, Prop, PropTy};
use super::print::name;
use crate::syntax::{Expr, ExprKind, Span};
use crate::types::{TypeDb, TypeScope, DATA_INTERFACE};

/// An input key, which Blueprints write by its name alone.
pub const KEY: &str = "/Script/InputCore.Key";

pub struct Program<'a> {
    pub db: &'a TypeDb,
    pub blueprints: Vec<Blueprint>,
    pub structs: Vec<UserStruct>,
    pub enums: Vec<UserEnum>,
    /// Assets that could not be read, each with why.
    pub unread: Vec<(String, anyhow::Error)>,
    /// The Blueprint being lifted, whose names a bare name finds before any type's.
    lifting: RefCell<Option<InScope>>,
}

/// What a bare name in a Blueprint's source finds before a type: a local, a parameter, or a member
/// of the class or of its parents.
struct InScope {
    names: HashSet<String>,
    /// Its nearest native ancestor, whose properties are members too.
    native: String,
}

pub struct Blueprint {
    /// The asset's name, as loom names the Blueprint.
    pub name: String,
    /// Its package, `/Game/...`.
    pub path: String,
    /// Its generated class's path, `/Game/.../BP_X.BP_X_C`.
    pub class: String,
    /// The parent class's path.
    pub parent: String,
    pub widget: bool,
    /// A Blueprint Interface, whose functions are only declared.
    pub interface: bool,
    /// The interfaces its class implements itself, by their class paths.
    pub interfaces: Vec<String>,
    /// Every function the class compiled, by its cooked name.
    pub functions: HashMap<String, Function>,
    /// The Blueprint as the input gives it.
    pub source: loom_cooked::Blueprint,
}

#[derive(Debug, Clone)]
pub struct Function {
    /// The name loom gives it, which is the cooked name unless that is not a loom name.
    pub name: String,
    pub params: Vec<Param>,
    pub pure: bool,
    /// It may be called where its object is only read.
    pub constant: bool,
    pub is_static: bool,
    pub access: Option<&'static str>,
    /// An event or custom event's stub, which only jumps into the event graph: the graph's
    /// offset it enters at, and the graph variables it copies its parameters into.
    pub stub: Option<Stub>,
    /// It overrides a function or event of a parent class.
    pub overrides: bool,
}

#[derive(Debug, Clone)]
pub struct Stub {
    pub entry: usize,
    /// Graph variable to the parameter it is copied from.
    pub copies: Vec<(String, String)>,
}

#[derive(Debug, Clone)]
pub struct Param {
    pub cooked: String,
    pub name: String,
    pub ty: PropTy,
    pub dir: Dir,
    /// A `Ref` the function may not change, which a call passes as it passes an input.
    pub constant: bool,
    /// The function's return value, which a call gives as its value rather than through an
    /// argument.
    pub ret: bool,
    /// What a call that leaves the parameter out passes, as `loom.cooked` writes a value, when
    /// the producer could read it.
    pub default: Option<serde_json::Value>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dir {
    In,
    /// Passed by reference: the caller's own variable.
    Ref,
    Out,
}

pub struct UserStruct {
    pub name: String,
    pub path: String,
    /// The struct's path as a type, `/Game/.../S.S`.
    pub type_path: String,
    /// Each field's cooked name, its name in loom, and its type, in order.
    pub fields: Vec<(String, String, PropTy)>,
    pub defaults: Values,
}

pub struct UserEnum {
    pub name: String,
    pub path: String,
    pub type_path: String,
    /// Each value's cooked name, and its name in loom.
    pub values: Vec<(String, String)>,
    /// Each value's label, in the same order, when it has one other than its name: its display
    /// name, with its namespace and key when it has one.
    pub labels: Vec<Option<(String, Option<(String, String)>)>>,
}

impl<'a> Program<'a> {
    pub fn read(db: &'a TypeDb, assets: Vec<Asset>) -> Result<Program<'a>> {
        let mut program = Program { db, blueprints: Vec::new(), structs: Vec::new(), enums: Vec::new(), unread: Vec::new(), lifting: RefCell::new(None) };
        for asset in assets {
            let path = asset.path().to_string();
            if let Err(err) = program.add(asset) {
                program.unread.push((path, err));
            }
        }
        Ok(program)
    }

    fn add(&mut self, asset: Asset) -> Result<()> {
        let name = asset.path().rsplit('/').next().unwrap_or_default().to_string();
        match asset {
            Asset::Struct(s) => {
                let mut fields = Vec::new();
                for p in &s.fields {
                    let prop = Prop::of(p)?;
                    fields.push((prop.name.clone(), own_name(field_name(&prop.name))?, prop.ty));
                }
                self.structs.push(UserStruct { type_path: format!("{}.{name}", s.path), name, path: s.path, fields, defaults: s.defaults });
            }
            Asset::Enum(e) => {
                let mut values: Vec<(i64, String, String, Option<(String, Option<(String, String)>)>)> = Vec::new();
                for v in &e.values {
                    // A value keeps its own name, which Blueprints and saved games hold it by, as
                    // the enum editor's NewEnumerator0, and the name it is shown by is its label,
                    // a localized text with its key where it has one.
                    let label = match &v.label {
                        None => None,
                        Some(loom_cooked::TextValue::Source(s)) => Some((s.clone(), None)),
                        Some(loom_cooked::TextValue::Text(loom_cooked::Text::Localized { source, key: Some(key), namespace })) => {
                            Some((source.clone(), Some((namespace.clone().unwrap_or_default(), key.clone()))))
                        }
                        Some(loom_cooked::TextValue::Text(loom_cooked::Text::Localized { source, key: None, .. })) => Some((source.clone(), None)),
                        Some(loom_cooked::TextValue::Text(loom_cooked::Text::Table { .. })) => not_yet!("enum {name}'s value {} shown by a string table's text", v.name),
                    };
                    // A label that is the name, and no more, is no label.
                    let label = label.filter(|(text, key)| key.is_some() || *text != v.name);
                    values.push((v.value, v.name.clone(), own_name(&v.name)?, label));
                }
                values.sort_by_key(|v| v.0);
                self.enums.push(UserEnum {
                    type_path: format!("{}.{name}", e.path),
                    name,
                    path: e.path,
                    labels: values.iter().map(|v| v.3.clone()).collect(),
                    values: values.into_iter().map(|(_, c, n, _)| (c, n)).collect(),
                });
            }
            Asset::Blueprint(source) => {
                let mut functions = HashMap::new();
                for f in &source.functions {
                    // A bound event's stub is named as a signature is, and is not one.
                    let bound = bound_stubs(&source)?.iter().any(|b| b.function == f.name);
                    if f.name.starts_with("ExecuteUbergraph_") || (f.name.ends_with("__DelegateSignature") && !bound) {
                        continue;
                    }
                    let function = read_function(f).with_context(|| format!("reading function {}", f.name))?;
                    functions.insert(f.name.clone(), function);
                }
                self.blueprints.push(Blueprint {
                    class: format!("{}.{}", source.path, source.class),
                    name,
                    path: source.path.clone(),
                    interface: source.parent == crate::types::INTERFACE,
                    parent: source.parent.clone(),
                    widget: source.widget,
                    interfaces: source.interfaces.clone(),
                    functions,
                    source: *source,
                });
            }
        }
        Ok(())
    }

    pub fn blueprint(&self, class: &str) -> Option<&Blueprint> {
        self.blueprints.iter().find(|b| b.class == class)
    }

    /// The type of a property an object of a class has, which a widget or a component template
    /// may set: one an input's Blueprint declares, of this class or a parent, or one the project's
    /// types give, whatever order the input holds the Blueprints in.
    pub fn settable_property(&self, class: &str, field: &str) -> Result<Option<PropTy>> {
        let mut class = class.to_string();
        while let Some(bp) = self.blueprint(&class) {
            if let Some(p) = bp.source.properties.iter().find(|p| p.name == field) {
                return Ok(Some(Prop::of(p)?.ty));
            }
            class = bp.parent.clone();
        }
        self.db.editable_property(&class, field).map(|p| PropTy::from_ty(&p.ty)).transpose()
    }

    /// Whether a class exposes a property on spawn, where an input's Blueprint declares it, of
    /// this class or a parent. The project's types do not say, so for any other it is not known.
    pub fn exposed_on_spawn(&self, class: &str, field: &str) -> Result<Option<bool>> {
        let mut class = class.to_string();
        while let Some(bp) = self.blueprint(&class) {
            if let Some(p) = bp.source.properties.iter().find(|p| p.name == field) {
                return Ok(Some(Prop::of(p)?.exposed));
            }
            class = bp.parent.clone();
        }
        Ok(None)
    }

    /// Whether a class has a dispatcher of that name: one of the program's Blueprints, from any
    /// input, or a class the project's types have.
    pub fn has_dispatcher(&self, class: &str, name: &str) -> Result<bool> {
        let mut class = class.to_string();
        while let Some(bp) = self.blueprint(&class) {
            if let Some(p) = bp.source.properties.iter().find(|p| p.name == name) {
                return Ok(matches!(Prop::of(p)?.ty, PropTy::MulticastDelegate));
            }
            class = bp.parent.clone();
        }
        Ok(self.db.dispatcher(&class, name)?.is_some())
    }

    /// A property code can set, as `settable_property` finds it, with its name as the class
    /// spells it, which may differ in case from the name a cook gives.
    pub fn settable_spelled(&self, class: &str, field: &str) -> Result<Option<(String, PropTy)>> {
        if let Some(ty) = self.settable_property(class, field)? {
            return Ok(Some((field.to_string(), ty)));
        }
        let mut owner = class.to_string();
        while let Some(bp) = self.blueprint(&owner) {
            if let Some(p) = bp.source.properties.iter().find(|p| p.name.eq_ignore_ascii_case(field)) {
                return Ok(Some((p.name.clone(), Prop::of(p)?.ty)));
            }
            owner = bp.parent.clone();
        }
        let Some(spelled) = self.db.property_spelling(&owner, field) else { return Ok(None) };
        Ok(self.settable_property(&owner, &spelled)?.map(|ty| (spelled, ty)))
    }

    pub fn user_struct(&self, path: &str) -> Option<&UserStruct> {
        self.structs.iter().find(|s| s.type_path == path)
    }

    pub fn user_enum(&self, path: &str) -> Option<&UserEnum> {
        self.enums.iter().find(|e| e.type_path == path)
    }

    /// A function of a class, found on the class or the first of its parents that declares it:
    /// one of the program's Blueprints, or the engine's or game's class.
    pub fn function(&self, class: &str, name: &str) -> Option<(String, Callee)> {
        let mut class = class.to_string();
        loop {
            if let Some(bp) = self.blueprint(&class) {
                if let Some(f) = bp.functions.get(name) {
                    return Some((class, Callee::Lifted(f.clone())));
                }
                class = bp.parent.clone();
                continue;
            }
            let sig = self.db.compiled_signature(&class, name)?;
            return Some((sig.owner.clone(), Callee::Native(sig)));
        }
    }

    /// Every interface an object of a class implements: its own, its parents', and those each
    /// of them extends.
    pub fn implemented(&self, class: &str) -> Vec<String> {
        let mut out: Vec<String> = Vec::new();
        let mut class = class.to_string();
        while let Some(bp) = self.blueprint(&class) {
            for interface in &bp.interfaces {
                if !out.contains(interface) {
                    out.push(interface.clone());
                }
            }
            class = bp.parent.clone();
        }
        for interface in self.db.interfaces_of(&class) {
            if !out.contains(&interface) {
                out.push(interface);
            }
        }
        out
    }

    /// Whether an interface, one of the program's or the engine's, declares a function.
    pub fn interface_declares(&self, interface: &str, name: &str) -> bool {
        match self.blueprint(interface) {
            Some(bp) => bp.functions.contains_key(name),
            None => self.db.interface_declares(interface, name),
        }
    }

    /// Whether a class is, or derives from, another.
    pub fn is_subclass(&self, class: &str, of: &str) -> bool {
        let mut class = class.to_string();
        loop {
            if class == of {
                return true;
            }
            match self.blueprint(&class) {
                Some(bp) => class = bp.parent.clone(),
                None => return self.db.is_subclass(&class, of),
            }
        }
    }

    /// The first class that is not one of the program's Blueprints, from this one up.
    pub fn native_ancestor(&self, class: &str) -> String {
        let mut class = class.to_string();
        while let Some(bp) = self.blueprint(&class) {
            class = bp.parent.clone();
        }
        class
    }

    /// How a source names a class: the Blueprint's name for one of the program's, the short name
    /// for the engine's or the game's when that names only it, else its path.
    pub fn class_name(&self, path: &str) -> Result<String> {
        let scope = TypeScope { folder: "", uses: &[] };
        if let Some(bp) = self.blueprint(path) {
            return Ok(self.own_name(path, &bp.name, self.db.class_in(&bp.name, true, &scope)));
        }
        let short = short(path);
        if matches!(self.db.class_in(short, false, &scope), Ok(Some(found)) if found == path) && !self.shadowed(short) {
            return Ok(short.to_string());
        }
        self.by_path(path, matches!(self.db.class_in(path, true, &scope), Ok(Some(_))))
    }

    pub fn struct_name(&self, path: &str) -> Result<String> {
        let scope = TypeScope { folder: "", uses: &[] };
        if let Some(s) = self.user_struct(path) {
            return Ok(self.own_name(path, &s.name, self.db.structure(&s.name, &scope)));
        }
        let short = short(path);
        if matches!(self.db.structure(short, &scope), Ok(Some(found)) if found == path) && !self.shadowed(short) {
            return Ok(short.to_string());
        }
        self.by_path(path, matches!(self.db.structure(path, &scope), Ok(Some(_))))
    }

    pub fn enum_name(&self, path: &str) -> Result<String> {
        let scope = TypeScope { folder: "", uses: &[] };
        if let Some(e) = self.user_enum(path) {
            return Ok(self.own_name(path, &e.name, self.db.enumeration(&e.name, &scope)));
        }
        let short = short(path);
        if matches!(self.db.enumeration(short, &scope), Ok(Some(found)) if found == path) && !self.shadowed(short) {
            return Ok(short.to_string());
        }
        self.by_path(path, matches!(self.db.enumeration(path, &scope), Ok(Some(_))))
    }

    /// How a source names one of the inputs' own assets, given what the project's types find by
    /// its name: its name, unless another of the inputs' assets, or a type of the project's types,
    /// has that name, as when two mods ship copies of one library or structs of one name; then
    /// its path.
    fn own_name(&self, path: &str, short: &str, found: Result<Option<String>>) -> String {
        let others = self.blueprints.iter().filter(|b| b.name == short).count()
            + self.structs.iter().filter(|s| s.name == short).count()
            + self.enums.iter().filter(|e| e.name == short).count();
        let elsewhere = match found {
            Ok(Some(found)) => found != path,
            Ok(None) => false,
            Err(_) => true,
        };
        if others > 1 || elsewhere { path.to_string() } else { short.to_string() }
    }

    /// A type written by its path. A native one the project's types do not have, such as one from
    /// a plugin the mod's project had and this one does not, is one no source could name.
    fn by_path(&self, path: &str, known: bool) -> Result<String> {
        if !known && path.starts_with("/Script/") {
            missing!("{path}, which the project's types do not have, so the project lacks the plugin or module that declares it");
        }
        Ok(path.to_string())
    }

    /// Whether one of the program's own assets has this name, so the engine's of the same name
    /// must be written by path.
    fn shadowed(&self, short: &str) -> bool {
        self.blueprints.iter().any(|b| b.name == short)
            || self.structs.iter().any(|s| s.name == short)
            || self.enums.iter().any(|e| e.name == short)
    }

    /// How a function body names a class as a value, as in `Class.f()` or `cast(x, Class)`: as a
    /// type is named, unless a local, a parameter or a member of the Blueprint being lifted has
    /// that name, which a bare name finds first; then by its path.
    pub fn class_value(&self, path: &str) -> Result<String> {
        let name = self.class_name(path)?;
        Ok(if self.in_scope(&name) { path.to_string() } else { name })
    }

    /// Whether a bare name in the Blueprint being lifted finds a local, a parameter or a member.
    fn in_scope(&self, short: &str) -> bool {
        self.lifting.borrow().as_ref().is_some_and(|l| l.names.contains(short) || self.db.property(&l.native, short).is_some())
    }

    /// Lifts `f` as the Blueprint `bp`'s source, so a type its function bodies name as a value
    /// is written by path where one of its names would be found instead.
    pub fn in_blueprint<T>(&self, bp: &Blueprint, f: impl FnOnce() -> T) -> T {
        let mut names = HashSet::new();
        let mut add = |properties: &[loom_cooked::Property]| names.extend(properties.iter().map(|p| p.name.clone()));
        let mut class = bp.class.clone();
        while let Some(b) = self.blueprint(&class) {
            add(&b.source.properties);
            class = b.parent.clone();
        }
        for function in &bp.source.functions {
            add(&function.properties);
        }
        names.extend(bp.source.components.iter().map(|c| c.name.clone()));
        fn widgets(w: &loom_cooked::Widget, names: &mut HashSet<String>) {
            names.insert(w.name.clone());
            for slot in &w.slots {
                widgets(&slot.content, names);
            }
        }
        if let Some(root) = &bp.source.widget_tree {
            widgets(root, &mut names);
        }
        let previous = self.lifting.replace(Some(InScope { names, native: class }));
        let out = f();
        self.lifting.replace(previous);
        out
    }

    /// A type as a source writes it, its names in backticks where they need them.
    pub fn type_name(&self, ty: &PropTy) -> Result<String> {
        Ok(match ty {
            PropTy::Bool => "bool".into(),
            PropTy::Int => "int".into(),
            PropTy::Int64 => "int64".into(),
            PropTy::Float => "float".into(),
            PropTy::Float32 => "float32".into(),
            PropTy::Str => "string".into(),
            PropTy::Name => "name".into(),
            PropTy::Text => "text".into(),
            PropTy::Byte => cannot!("a byte, which loom has no type for"),
            PropTy::Object(c) | PropTy::Interface(c) => name(&self.class_name(c)?),
            PropTy::Class(c) => format!("class<{}>", name(&self.class_name(c)?)),
            PropTy::SoftObject(c) => format!("soft<{}>", name(&self.class_name(c)?)),
            PropTy::SoftClass(c) => format!("soft<class<{}>>", name(&self.class_name(c)?)),
            PropTy::Struct(s) => name(&self.struct_name(s)?),
            PropTy::Enum(e) => name(&self.enum_name(e)?),
            PropTy::Array(t) => format!("array<{}>", self.type_name(t)?),
            PropTy::Set(t) => format!("set<{}>", self.type_name(t)?),
            PropTy::Map(k, v) => format!("map<{}, {}>", self.type_name(k)?, self.type_name(v)?),
            PropTy::Delegate | PropTy::MulticastDelegate => cannot!("a variable that holds a delegate"),
        })
    }

    /// The defaults a function's source can write, by cooked name: those of its last inputs, as
    /// far back as each has one, since a source gives a default only to an input after which
    /// every input has one. Outputs and the world context, which a source doesn't give, don't
    /// count.
    pub fn param_defaults(&self, f: &Function) -> Result<HashMap<String, Expr>> {
        let mut defaults = HashMap::new();
        for p in f.params.iter().rev().filter(|p| !p.ret && p.dir != Dir::Out && p.cooked != "__WorldContext") {
            let Some(value) = &p.default else { break };
            let value = match self.literal(&p.ty, value).with_context(|| format!("parameter {}'s default", p.cooked))? {
                Some(v) => v,
                None => self.zero(&p.ty)?,
            };
            defaults.insert(p.cooked.clone(), value);
        }
        Ok(defaults)
    }

    /// A value of a type as a literal, from the JSON of a class's defaults. None is the type's
    /// zero, which a variable need not be given.
    pub fn literal(&self, ty: &PropTy, v: &Value) -> Result<Option<Expr>> {
        self.literal_as(ty, v, false)
    }

    /// A value a cooked object saves, as a literal. A cook saves only what differs from the
    /// object's archetype, so a value at its zero is one the archetype does not have, and is
    /// written: a widget's `RenderOpacity` 0, a button's `IsFocusable` false, a brush's margins at
    /// 0. A struct's field at its zero is kept too, unless the struct's type does not have it, as
    /// for a field only the editor has.
    pub fn saved(&self, ty: &PropTy, v: &Value) -> Result<Option<Expr>> {
        self.literal_as(ty, v, true)
    }

    fn literal_as(&self, ty: &PropTy, v: &Value, saved: bool) -> Result<Option<Expr>> {
        let e = |kind| Some(Expr { kind, span: Span::default() });
        Ok(match (ty, v) {
            (_, Value::Null) => None,
            (PropTy::Struct(_), Value::Object(_)) | (PropTy::Array(_) | PropTy::Set(_), Value::Array(_)) | (PropTy::Map(..), Value::Array(_)) => self.container(ty, v, saved)?,
            (PropTy::Bool, Value::Bool(false)) | (PropTy::Str | PropTy::Name, Value::String(_)) | (PropTy::Byte | PropTy::Int | PropTy::Int64 | PropTy::Float | PropTy::Float32, Value::Number(_))
                if saved && self.literal_as(ty, v, false)?.is_none() =>
            {
                Some(self.zero(ty)?)
            }
            // A zero is what a value starts as, so it need not be written.
            (PropTy::Bool, Value::Bool(false)) => None,
            (PropTy::Byte | PropTy::Int | PropTy::Int64 | PropTy::Float | PropTy::Float32, Value::Number(n)) if n.as_f64() == Some(0.0) => None,
            (PropTy::Str | PropTy::Name, Value::String(s)) if s.is_empty() || (matches!(ty, PropTy::Name) && s == "None") => None,
            (PropTy::Bool, Value::Bool(b)) => e(ExprKind::Bool(*b)),
            (PropTy::Byte | PropTy::Int | PropTy::Int64, Value::Number(n)) => e(ExprKind::Int(n.as_i64().ok_or_else(|| refusal!(Unexpected, "{n} where a whole number should be"))?)),
            (PropTy::Float | PropTy::Float32, Value::Number(n)) => e(ExprKind::Float(n.as_f64().unwrap_or(0.0))),
            (PropTy::Str | PropTy::Name, Value::String(s)) => e(ExprKind::Str(s.clone())),
            // A text no language translates is its source string.
            (PropTy::Text, Value::String(s)) => e(ExprKind::Str(s.clone())),
            (PropTy::Text, Value::Object(_)) => match loom_cooked::Text::deserialize(v) {
                Ok(text) => e(text_expr(&text)),
                Err(err) => unexpected!("{v} where a text should be: {err}"),
            },
            (PropTy::Enum(path), Value::String(s)) => e(self.enum_value(path, s)?.kind),
            (PropTy::Object(_) | PropTy::Class(_) | PropTy::SoftObject(_) | PropTy::SoftClass(_), Value::String(s)) => {
                if !s.starts_with('/') {
                    unexpected!("{s} where an object's path should be");
                }
                e(ExprKind::Path(s.clone()))
            }
            // A struct the engine reads from text of its own, with no fields the types show, such
            // as a movie scene's frame range, is that text.
            (PropTy::Struct(path), Value::String(s)) if self.db.field_order(path).is_some_and(<[String]>::is_empty) => e(ExprKind::Str(s.clone())),
            (ty, v) => not_yet!("a default of {}: {v}", self.type_name(ty).unwrap_or_else(|_| format!("{ty:?}"))),
        })
    }

    /// A struct, array, set or map value as a literal; `saved` as for `saved`.
    fn container(&self, ty: &PropTy, v: &Value, saved: bool) -> Result<Option<Expr>> {
        let e = |kind| Some(Expr { kind, span: Span::default() });
        Ok(match (ty, v) {
            (PropTy::Struct(path), Value::Object(fields)) => {
                let mut made = Vec::new();
                for (cooked, value) in fields {
                    // A field at its zero is as the struct starts, so it is not written, even
                    // one only the editor has. So is a fixed-size field whose every item is.
                    if is_zero(value) && (!saved || self.struct_field(path, cooked).is_err()) {
                        continue;
                    }
                    // A fixed-size field's items, each left off or null at its zero, padded to
                    // its size. Every item at its zero is the field's zero.
                    let dim = if self.user_struct(path).is_none() { self.db.field_dim(path, &self.field_spelling(path, cooked)) } else { None };
                    let padded;
                    let value = match (dim, value) {
                        (Some(dim), Value::Array(items)) => {
                            if items.len() > dim {
                                unexpected!("{} items for {}'s {cooked}, which holds {dim}", items.len(), short(path));
                            }
                            if items.iter().all(is_zero) {
                                continue;
                            }
                            let mut items = items.clone();
                            items.resize(dim, Value::Null);
                            padded = Value::Array(items);
                            &padded
                        }
                        _ => value,
                    };
                    let (name, fty) = self.struct_field(path, cooked)?;
                    if let Some(lit) = self.literal_as(&fty, value, saved)? {
                        made.push((name, lit));
                    }
                }
                // Every field at its zero is the struct's zero.
                let name = self.struct_name(path)?;
                if made.is_empty() && !saved { None } else { e(self.made(path, name, made)) }
            }
            (PropTy::Array(inner) | PropTy::Set(inner), Value::Array(items)) => {
                if items.is_empty() {
                    return Ok(if saved { Some(self.zero(ty)?) } else { None });
                }
                let mut out = Vec::new();
                for item in items {
                    out.push(self.literal_as(inner, item, saved)?.map_or_else(|| self.zero(inner), Ok)?);
                }
                e(ExprKind::ArrayLiteral(out))
            }
            (PropTy::Map(k, val), Value::Array(entries)) => {
                if entries.is_empty() {
                    return Ok(if saved { Some(self.zero(ty)?) } else { None });
                }
                let mut out = Vec::new();
                for entry in entries {
                    let Some([key, value]) = entry.as_array().map(Vec::as_slice) else {
                        unexpected!("{entry} where a map's [key, value] pair should be")
                    };
                    out.push((
                        self.literal_as(k, key, saved)?.map_or_else(|| self.zero(k), Ok)?,
                        self.literal_as(val, value, saved)?.map_or_else(|| self.zero(val), Ok)?,
                    ));
                }
                e(ExprKind::MapLiteral(out))
            }
            _ => unreachable!("container is given only a struct, array, set or map"),
        })
    }

    /// The type of a variable the bytecode reads or sets: the input's own property where it gives
    /// one, else the property its owner declares, among the program's assets or the project's
    /// types.
    pub fn variable_ty(&self, v: &loom_cooked::Variable) -> Result<PropTy> {
        if let Some(p) = &v.property {
            return PropTy::of(&p.ty);
        }
        let name = &v.name;
        // A function's local or parameter, which only a function the input holds declares.
        if let Some((class, function)) = v.owner.split_once(':') {
            let declared = self.blueprint(class).and_then(|bp| bp.source.functions.iter().find(|f| f.name == function)).and_then(|f| f.properties.iter().find(|p| p.name == *name));
            return match declared {
                Some(p) => PropTy::of(&p.ty),
                None => unexpected!("{function}'s {name}, which the input does not declare"),
            };
        }
        if let Some(s) = self.user_struct(&v.owner) {
            return s.fields.iter().find(|(c, _, _)| c == name).map(|(_, _, t)| t.clone()).ok_or_else(|| refusal!(Unexpected, "{name}, which {} does not have", s.name));
        }
        // A member of one of the program's Blueprints, or of their native ancestor.
        let mut class = v.owner.clone();
        while let Some(bp) = self.blueprint(&class) {
            if let Some(p) = bp.source.properties.iter().find(|p| p.name == *name) {
                return PropTy::of(&p.ty);
            }
            class = bp.parent.clone();
        }
        if let Some(ty) = self.db.editable_field(&class, &self.field_spelling(&class, name)) {
            return PropTy::from_ty(&ty);
        }
        if let Some(p) = self.db.property(&class, name) {
            return PropTy::from_ty(&p.ty);
        }
        missing!("{}'s {name}, which the project's types do not have", short(&v.owner))
    }

    /// Whether an object the bytecode names is a class: one of the program's Blueprints', one the
    /// project's types have, a Blueprint's generated class, or an object of a C++ module that is
    /// not a struct or an enum the project's types have, which can only be a class they lack.
    pub fn is_class(&self, path: &str) -> bool {
        let scope = TypeScope { folder: "", uses: &[] };
        let object = super::input::object_name(path);
        if self.blueprint(path).is_some() || matches!(self.db.class_in(path, true, &scope), Ok(Some(_))) {
            return true;
        }
        if object.starts_with("Default__") {
            return false;
        }
        if super::input::from_script(path) {
            return !matches!(self.db.structure(path, &scope), Ok(Some(_))) && !matches!(self.db.enumeration(path, &scope), Ok(Some(_)));
        }
        object.ends_with("_C")
    }

    /// The fields a component's template sets, as literals, at their zero too (`saved`).
    /// `what` names the component, for a message.
    pub fn template_fields(&self, class: &str, template: &Values, what: &str) -> Result<Vec<(String, Expr)>> {
        let mut fields = Vec::new();
        for (field, value) in template {
            if super::input::cook_only(field) {
                continue;
            }
            if let Some(holder) = self.asset_fields_holder(class, field) {
                let made = self.asset_fields(&holder, template, value).with_context(|| format!("{what}'s {field}"))?;
                fields.push((field.clone(), made));
                continue;
            }
            let (spelled, ty) = self.settable_spelled(class, field)?.ok_or_else(|| refusal!(Unexpected, "{what}'s {field}, which its class does not have"))?;
            if let Some(lit) = self.saved(&ty, value).with_context(|| format!("{what}'s {field}"))? {
                fields.push((spelled, lit));
            }
        }
        Ok(fields)
    }

    /// The fields a component's template sets, as `template_fields` gives them, then each field
    /// its default subobjects set, by its path through the field that holds the subobject,
    /// `m_heatComponent.CenterHeat`.
    pub fn component_fields(&self, package: &str, c: &loom_cooked::Component, what: &str) -> Result<Vec<(String, Expr)>> {
        let (values, held) = self.subobject_values(package, c, what)?;
        let mut fields = self.template_fields(&c.class, &values, what)?;
        for (path, ty, value) in held {
            if let Some(lit) = self.saved(&ty, value).with_context(|| format!("{what}'s {}", path.join(".")))? {
                fields.push((path.join("."), lit));
            }
        }
        Ok(fields)
    }

    /// A component's values without each field that holds one of its default subobjects, which
    /// is the subobject the constructor gives it, and each field the subobjects set, by its path
    /// through the field that holds it, with its type. `package` is the Blueprint's, which holds
    /// the component.
    pub fn subobject_values<'c>(&self, package: &str, c: &'c loom_cooked::Component, what: &str) -> Result<(Values, Vec<(Vec<String>, PropTy, &'c Value)>)> {
        let mut values = c.values.clone();
        let mut held = Vec::new();
        for (field, sub) in &c.subobjects {
            if let Some(value) = values.remove(field) {
                if !own_subobject(package, &c.name, &value) {
                    unexpected!("{what}'s {field} holds a default subobject, but is set to {value}, which is not one of the component's own");
                }
            }
            let (spelled, ty) = self.settable_spelled(&c.class, field)?.ok_or_else(|| refusal!(Unexpected, "{what}'s {field}, which its class does not have"))?;
            let PropTy::Object(class) = &ty else {
                unexpected!("{what}'s {field} holds a default subobject, but is not an object");
            };
            for (f, value) in sub {
                if super::input::cook_only(f) {
                    continue;
                }
                let (sub_spelled, sub_ty) =
                    self.settable_spelled(class, f)?.ok_or_else(|| refusal!(Unexpected, "{what}'s {field}.{f}, which {} does not have", short(class)))?;
                held.push((vec![spelled.clone(), sub_spelled], sub_ty, value));
            }
        }
        // Any other object of the component's own is one it made itself, which the input gives
        // no values of, such as the body setup a dynamic mesh component makes when it loads, or
        // instanced subobjects inside an array/struct field like AssetUserData.
        if let Some((field, path)) = values
            .iter()
            .filter(|(f, _)| self.asset_fields_holder(&c.class, f).is_none())
            .find_map(|(f, v)| find_own_subobject(package, &c.name, v).map(|p| (f, p)))
        {
            cannot!("{what}'s {field}, which holds {path}, an object the component made itself but not as a default subobject");
        }
        Ok((values, held))
    }

    /// A struct made with the fields given, as a source writes it. A key is written by its name,
    /// as its pin holds it, since Blueprints can't set its field.
    pub fn made(&self, path: &str, name: String, fields: Vec<(String, Expr)>) -> ExprKind {
        if path == KEY {
            if let [(field, Expr { kind: ExprKind::Str(key), .. })] = fields.as_slice() {
                if field == "KeyName" {
                    return ExprKind::Str(key.clone());
                }
            }
        }
        ExprKind::Make(name, fields)
    }

    /// The property that holds the asset a property's fields come from, when they come from one,
    /// as a Niagara component's user parameters come from the system in its `Asset`.
    fn asset_fields_holder(&self, class: &str, field: &str) -> Option<String> {
        let mut class = class.to_string();
        while let Some(bp) = self.blueprint(&class) {
            if bp.source.properties.iter().any(|p| p.name == field) {
                return None;
            }
            class = bp.parent.clone();
        }
        self.db.asset_fields_holder(&class, field)
    }

    /// A property whose fields come from the asset the template holds in `holder`, such as a
    /// Niagara component's user parameters, as that asset's struct: `NS_Sparks(Rate: 2.5)`.
    fn asset_fields(&self, holder: &str, template: &Values, value: &Value) -> Result<Expr> {
        let e = |kind| Expr { kind, span: Span::default() };
        let Some(Value::String(asset)) = template.get(holder) else {
            unexpected!("fields with no {holder} to take them from");
        };
        let given: Vec<loom_cooked::AssetField> =
            serde_json::from_value(value.clone()).map_err(|err| refusal!(Unexpected, "{value} where an asset's fields should be: {err}"))?;
        let mut made = Vec::new();
        for field in given {
            // A Niagara parameter is kept in its namespace, and a component overrides only the
            // user parameters, which a source names without it.
            let name = field.name.strip_prefix("User.").unwrap_or(&field.name).to_string();
            if field.ty.starts_with(DATA_INTERFACE) {
                made.push((name, self.data_interface(&field.ty, &field.value).with_context(|| format!("{}'s {}", short(asset), field.name))?));
                continue;
            }
            let ty = self.asset_field_type(&field.ty).with_context(|| format!("{}'s {}", short(asset), field.name))?;
            let lit = match (&ty, &field.value) {
                (PropTy::Enum(path), Value::Number(n)) => {
                    let n = n.as_i64().ok_or_else(|| refusal!(Unexpected, "{n} where an enum's number should be"))?;
                    self.enum_number(path, n)?
                }
                // Every field given is set, even to its zero, which the asset's own value may not be.
                _ => match self.literal(&ty, &field.value).with_context(|| format!("{}'s {}", short(asset), field.name))? {
                    Some(lit) => lit,
                    None => self.zero(&ty)?,
                },
            };
            made.push((name, lit));
        }
        // Written by the asset's own name, so the source parses and names the asset whether or not
        // the types hold it yet. `loom check` refuses it until a build has loaded the asset, and
        // the build's loop over missing types loads it.
        let name = match self.db.structure(asset, &TypeScope { folder: "", uses: &[] }) {
            Ok(Some(_)) => self.struct_name(asset)?,
            _ => short(asset).to_string(),
        };
        Ok(e(ExprKind::Make(name, made)))
    }

    /// A data interface parameter's value, the object the component owns for it, as its class with
    /// the fields it sets: `NiagaraDataInterfaceCurve(Curve: ...)`.
    fn data_interface(&self, ty: &str, value: &Value) -> Result<Expr> {
        let (Some(Value::String(class)), Some(Value::Object(values))) = (value.get("class"), value.get("values")) else {
            cannot!("a data interface parameter given as {value}, where Loom's input gives the object's class and values");
        };
        if !self.is_subclass(class, ty) {
            unexpected!("a data interface parameter of type {}, given a {}", short(ty), short(class));
        }
        // Its MergeId is the editor's identity for the object, which each new one is given.
        let values: Values = values.clone().into_iter().filter(|(field, _)| field != "MergeId").collect();
        let fields = self.template_fields(class, &values, &format!("the {}", short(class)))?;
        let name = super::print::name(&self.class_name(class)?);
        Ok(Expr { kind: ExprKind::Make(name, fields), span: Span::default() })
    }

    /// The type a source gives a field of an asset, from the asset's type for it, by path.
    fn asset_field_type(&self, ty: &str) -> Result<PropTy> {
        let core = |name: &str| PropTy::Struct(format!("/Script/CoreUObject.{name}"));
        let scope = TypeScope { folder: "", uses: &[] };
        Ok(match ty {
            "/Script/Niagara.NiagaraFloat" => PropTy::Float,
            "/Script/Niagara.NiagaraInt32" => PropTy::Int,
            "/Script/Niagara.NiagaraBool" => PropTy::Bool,
            "/Script/CoreUObject.Vector2f" => core("Vector2D"),
            "/Script/CoreUObject.Vector3f" | "/Script/Niagara.NiagaraPosition" => core("Vector"),
            "/Script/CoreUObject.Vector4f" => core("Vector4"),
            "/Script/CoreUObject.Quat4f" => core("Quat"),
            "/Script/CoreUObject.LinearColor" => core("LinearColor"),
            t if matches!(self.db.enumeration(t, &scope), Ok(Some(_))) || self.user_enum(t).is_some() => PropTy::Enum(t.to_string()),
            t if matches!(self.db.class_in(t, true, &scope), Ok(Some(_))) => PropTy::Object(t.to_string()),
            t => not_yet!("a parameter of type {t}"),
        })
    }

    /// The zero of a type, written out, for a local that must be declared before it is set.
    pub fn zero(&self, ty: &PropTy) -> Result<Expr> {
        let kind = match ty {
            PropTy::Bool => ExprKind::Bool(false),
            PropTy::Int | PropTy::Int64 | PropTy::Byte => ExprKind::Int(0),
            PropTy::Float | PropTy::Float32 => ExprKind::Float(0.0),
            PropTy::Str | PropTy::Name | PropTy::Text => ExprKind::Str(String::new()),
            PropTy::Object(_) | PropTy::Class(_) | PropTy::SoftObject(_) | PropTy::SoftClass(_) | PropTy::Interface(_) => ExprKind::Null,
            PropTy::Enum(path) => ExprKind::Call(self.enum_name(path)?, vec![Expr { kind: ExprKind::Int(0), span: Span::default() }], false),
            PropTy::Struct(path) => ExprKind::Make(self.struct_name(path)?, Vec::new()),
            PropTy::Array(_) | PropTy::Set(_) => ExprKind::EmptyArray,
            PropTy::Map(..) => ExprKind::MapLiteral(Vec::new()),
            PropTy::Delegate | PropTy::MulticastDelegate => cannot!("the zero of a delegate"),
        };
        Ok(Expr { kind, span: Span::default() })
    }

    /// The ways a type's zero is written: an enum's as its first value too, a name's as `None`,
    /// and a float's as an int.
    pub fn written_zeros(&self, ty: &PropTy) -> Vec<Expr> {
        let e = |kind| Expr { kind, span: Span::default() };
        let mut zeros: Vec<Expr> = self.zero(ty).into_iter().collect();
        match ty {
            PropTy::Enum(path) => zeros.extend(self.enum_number(path, 0)),
            PropTy::Name => zeros.push(e(ExprKind::Str("None".into()))),
            PropTy::Float | PropTy::Float32 => zeros.push(e(ExprKind::Int(0))),
            _ => {}
        }
        zeros
    }

    /// Whether a value is its type's zero, as it is written.
    pub fn is_zero(&self, ty: &PropTy, value: &Expr) -> bool {
        self.written_zeros(ty).iter().any(|z| super::loops::same(z, value))
    }

    /// `Enum.Value`, for a value named as the input names it, without the enum's name.
    pub fn enum_value(&self, path: &str, cooked: &str) -> Result<Expr> {
        let e = |kind| Expr { kind, span: Span::default() };
        let enum_name = self.enum_name(path)?;
        let value = match self.user_enum(path) {
            Some(u) => u
                .values
                .iter()
                .find(|(c, _)| c == cooked)
                .map(|(_, n)| n.clone())
                .ok_or_else(|| refusal!(Unexpected, "{cooked}, which {} does not have", u.name))?,
            None => cooked.to_string(),
        };
        Ok(e(ExprKind::Member(Box::new(e(ExprKind::Name(enum_name))), value)))
    }

    /// A native struct's field as the project's types spell it. The engine's names ignore case,
    /// so the bytecode may spell one as the mod's project did, `Count` for `count`.
    pub fn field_spelling(&self, path: &str, cooked: &str) -> String {
        self.db
            .field_order(path)
            .and_then(|order| order.iter().find(|f| f.eq_ignore_ascii_case(cooked)))
            .cloned()
            .unwrap_or_else(|| cooked.to_string())
    }

    /// The value of an enum that stands for a number.
    pub fn enum_number(&self, path: &str, n: i64) -> Result<Expr> {
        let e = |kind| Expr { kind, span: Span::default() };
        let name = match self.user_enum(path) {
            Some(u) => u.values.get(n as usize).map(|(_, v)| v.clone()),
            None => self.db.enum_values(path).get(n as usize).cloned(),
        };
        match name {
            Some(value) => Ok(e(ExprKind::Member(Box::new(e(ExprKind::Name(self.enum_name(path)?))), value))),
            None => Ok(e(ExprKind::Call(self.enum_name(path)?, vec![e(ExprKind::Int(n))], false))),
        }
    }

    /// A field of a struct by its cooked name: its name in loom and its type.
    pub fn struct_field(&self, path: &str, cooked: &str) -> Result<(String, PropTy)> {
        if let Some(s) = self.user_struct(path) {
            return s
                .fields
                .iter()
                .find(|(c, _, _)| c == cooked)
                .map(|(_, n, t)| (n.clone(), t.clone()))
                .ok_or_else(|| refusal!(Unexpected, "{cooked}, which {} does not have", s.name));
        }
        // A field's name is an FName, which the engine compares without case: a cook may spell it
        // as the game first did, `points`, where the editor's types have `Points`.
        let spelled = self.field_spelling(path, cooked);
        let ty = self.db.editable_field(path, &spelled).ok_or_else(|| refusal!(Unexpected, "{cooked}, which {} does not have", short(path)))?;
        Ok((spelled, PropTy::from_ty(&ty)?))
    }

    /// A struct's fields' names in loom, in the order they are declared, whatever their types:
    /// what reads a field by name needs no more, even where a field's type is one loom cannot write.
    pub fn struct_field_names(&self, path: &str) -> Result<Vec<String>> {
        if let Some(s) = self.user_struct(path) {
            return Ok(s.fields.iter().map(|(_, n, _)| n.clone()).collect());
        }
        self.struct_name(path)?;
        Ok(self.db.field_order(path).ok_or_else(|| refusal!(Unexpected, "{path} where a struct should be"))?.to_vec())
    }

    /// A struct's fields' names in loom and types, in the order its compiled constants give them.
    pub fn struct_fields(&self, path: &str) -> Result<Vec<(String, PropTy)>> {
        if let Some(s) = self.user_struct(path) {
            return Ok(s.fields.iter().map(|(_, n, t)| (n.clone(), t.clone())).collect());
        }
        // A struct the project's types lack says so, rather than that there is no such struct.
        self.struct_name(path)?;
        let order = self.db.field_order(path).ok_or_else(|| refusal!(Unexpected, "{path} where a struct should be"))?;
        order
            .iter()
            .map(|name| {
                let ty = self.db.editable_field(path, name).ok_or_else(|| refusal!(Inexpressible, "{}'s field {name}", short(path)))?;
                Ok((name.clone(), PropTy::from_ty(&ty)?))
            })
            .collect()
    }
}

/// An event bound to a dispatcher of one of a class's components or widgets: the component's or
/// widget's variable, the dispatcher, and the stub the dispatcher calls.
#[derive(Debug, Clone)]
pub struct ComponentBinding {
    pub component: String,
    pub dispatcher: String,
    pub function: String,
}

/// The events a class binds to its components' or widgets' dispatchers, as its
/// `ComponentDelegateBinding` holds them.
/// The events a class binds to its components' or widgets' dispatchers whose stubs are their
/// handlers: those Loom's build did not build into a function of its own, which is the handler
/// then, the stub only calling it.
pub fn bound_stubs(source: &loom_cooked::Blueprint) -> Result<Vec<ComponentBinding>> {
    let mut bound = component_bindings(&source.dynamic_bindings)?;
    bound.retain(|b| !source.functions.iter().any(|f| f.name == crate::built::bound_function(&b.component, &b.dispatcher)));
    Ok(bound)
}

pub fn component_bindings(bindings: &[loom_cooked::DynamicBinding]) -> Result<Vec<ComponentBinding>> {
    let mut out = Vec::new();
    for binding in bindings.iter().filter(|b| b.class == "/Script/Engine.ComponentDelegateBinding") {
        let Some(Value::Array(entries)) = binding.values.get("ComponentDelegateBindings") else {
            unexpected!("a ComponentDelegateBinding with no ComponentDelegateBindings");
        };
        for entry in entries {
            let field = |name: &str| entry.get(name).and_then(Value::as_str).map(String::from).ok_or_else(|| refusal!(Unexpected, "a component delegate binding with no {name}"));
            out.push(ComponentBinding { component: field("ComponentPropertyName")?, dispatcher: field("DelegatePropertyName")?, function: field("FunctionNameToBind")? });
        }
    }
    Ok(out)
}

/// A function a call reaches.
#[derive(Debug, Clone)]
pub enum Callee {
    Lifted(Function),
    Native(crate::types::CompiledSignature),
}

impl PropTy {
    pub fn from_ty(ty: &crate::types::Ty) -> Result<PropTy> {
        use crate::types::{Ty, Width};
        Ok(match ty {
            Ty::Bool => PropTy::Bool,
            Ty::Byte => PropTy::Byte,
            Ty::Int => PropTy::Int,
            Ty::Int64 => PropTy::Int64,
            // Lifted as the Blueprint integer that holds it.
            Ty::Sized(Width::Int8 | Width::Int16 | Width::UInt16) => PropTy::Int,
            Ty::Sized(Width::UInt32 | Width::UInt64) => PropTy::Int64,
            Ty::Float => PropTy::Float,
            Ty::Str => PropTy::Str,
            Ty::Name => PropTy::Name,
            Ty::Text => PropTy::Text,
            Ty::Object(p) => PropTy::Object(p.clone()),
            Ty::Class(p) => PropTy::Class(p.clone()),
            Ty::Struct(p) => PropTy::Struct(p.clone()),
            Ty::Enum(p) => PropTy::Enum(p.clone()),
            Ty::Array(t) => PropTy::Array(Box::new(PropTy::from_ty(t)?)),
            Ty::Set(t) => PropTy::Set(Box::new(PropTy::from_ty(t)?)),
            Ty::Map(k, v) => PropTy::Map(Box::new(PropTy::from_ty(k)?), Box::new(PropTy::from_ty(v)?)),
            Ty::SoftObject(p) => PropTy::SoftObject(p.clone()),
            Ty::SoftClass(p) => PropTy::SoftClass(p.clone()),
            Ty::Interface(p) => PropTy::Interface(p.clone()),
            Ty::Delegate(_) => PropTy::Delegate,
            Ty::Null | Ty::Record(_) => unexpected!("{ty} as a property's type"),
            // Only a template's field can be one, which `template_fields` reads itself.
            Ty::AssetFields(_) => unexpected!("{ty} where a value of its own type should be"),
        })
    }

    /// A type as the type dump spells it.
    pub fn from_dump(s: &str) -> Result<PropTy> {
        let ty = crate::types::Ty::from_dump(s).ok_or_else(|| refusal!(NotYet, "a parameter of type {s}"))?;
        PropTy::from_ty(&ty)
    }
}

fn read_function(f: &loom_cooked::Function) -> Result<Function> {
    use loom_cooked::Param as Passed;
    let mut params = Vec::new();
    for p in &f.properties {
        let prop = Prop::of(p)?;
        let Some(passed) = prop.param else { continue };
        let dir = match passed {
            Passed::In => Dir::In,
            Passed::Ref => Dir::Ref,
            Passed::Out | Passed::Return => Dir::Out,
        };
        if p.constant && dir != Dir::Ref {
            unexpected!("{}'s parameter {} is const but not passed by reference", f.name, p.name);
        }
        let ret = passed == Passed::Return;
        let default = if dir == Dir::In { p.default.clone() } else { None };
        params.push(Param { name: own_name(&prop.name)?, cooked: prop.name, ty: prop.ty, dir, constant: p.constant, ret, default });
    }
    let stub = read_stub(f)?;
    Ok(Function {
        // The function loom's build compiles an `on` handler into, which the lifter reads back
        // as the handler.
        name: if super::loom_built::keeps_name(&f.name) { f.name.clone() } else { own_name(&f.name)? },
        params,
        pure: f.pure,
        constant: f.constant,
        is_static: f.is_static,
        access: match f.access {
            Some(loom_cooked::Access::Private) => Some("private"),
            Some(loom_cooked::Access::Protected) if !f.event => Some("protected"),
            _ => None,
        },
        stub,
        overrides: f.overrides,
    })
}

/// An event's stub: parameters copied into the event graph's variables, then a call of the graph
/// at the event's entry point, then the end.
fn read_stub(f: &loom_cooked::Function) -> Result<Option<Stub>> {
    let Some(code) = &f.bytecode else { return Ok(None) };
    let mut copies = Vec::new();
    for s in code {
        match &s.expr {
            Cooked::Nothing => {}
            Cooked::LetOnPersistentFrame { variable, value } => match value.as_ref() {
                Cooked::Local { variable: param } | Cooked::LocalOut { variable: param } | Cooked::Instance { variable: param } | Cooked::Default { variable: param } => {
                    copies.push((variable.name.clone(), param.name.clone()))
                }
                _ => return Ok(None),
            },
            Cooked::Call { function, args } => {
                let (_, name) = split_function(function)?;
                if !name.starts_with("ExecuteUbergraph_") {
                    return Ok(None);
                }
                let entry = match args.first() {
                    Some(Cooked::Int { value }) => usize::try_from(*value).ok(),
                    Some(Cooked::SkipOffset { to }) => Some(*to as usize),
                    _ => None,
                };
                let entry = entry.ok_or_else(|| refusal!(Unexpected, "a call of the event graph with no entry point"))?;
                return Ok(Some(Stub { entry, copies }));
            }
            _ => return Ok(None),
        }
    }
    Ok(None)
}

/// Whether a cooked value is its type's zero: nothing, false, 0, an empty string or name, or a
/// struct, array or map of zeroes.
fn is_zero(v: &Value) -> bool {
    match v {
        Value::Null => true,
        Value::Bool(b) => !b,
        Value::Number(n) => n.as_f64() == Some(0.0),
        Value::String(s) => s.is_empty() || s == "None",
        Value::Array(items) => items.is_empty(),
        Value::Object(fields) => fields.values().all(is_zero),
    }
}

/// The last part of a path: `/Script/Engine.Actor` is `Actor`.
pub fn short(path: &str) -> &str {
    path.rsplit(['.', '/']).next().unwrap_or(path)
}

/// A name the asset has, which a source keeps as it is, in backticks where it needs them. It fails
/// for one no source can write, rather than renaming what other assets find by that name.
pub fn own_name(name: &str) -> Result<String> {
    if crate::syntax::written_name(name).is_none() {
        cannot!("the name {name:?}");
    }
    if name.starts_with(crate::syntax::RESERVED_PREFIX) {
        cannot!("the name {name}, since loom keeps names that start with {} for names it makes itself", crate::syntax::RESERVED_PREFIX);
    }
    Ok(name.to_string())
}

/// A text as a source writes it, as the engine writes one in text: a localized text by its
/// namespace, key and source, `nsloctext(...)`, one from a string table by the table and key,
/// `loctable(...)`, and one with no key, which no language translates, by its source string.
pub(super) fn text_expr(text: &loom_cooked::Text) -> ExprKind {
    let s = |v: &str| Expr { kind: ExprKind::Str(v.to_string()), span: Span::default() };
    match text {
        loom_cooked::Text::Localized { source, key: None, .. } => ExprKind::Str(source.clone()),
        loom_cooked::Text::Localized { source, key: Some(key), namespace } => {
            ExprKind::Call("nsloctext".into(), vec![s(namespace.as_deref().unwrap_or("")), s(key), s(source)], false)
        }
        loom_cooked::Text::Table { table, key } => ExprKind::Call("loctable".into(), vec![s(table), s(key)], false),
    }
}

/// A name the lifter makes up, for one of the compiler's locals, from words: letters, digits and
/// underscores, not starting with a digit, and not a reserved word. `Get Localized Option` is
/// `GetLocalizedOption`.
pub fn invented(name: &str) -> String {
    let mut out = String::new();
    let mut upper = false;
    for c in name.chars() {
        if c.is_ascii_alphanumeric() || c == '_' {
            out.push(if upper { c.to_ascii_uppercase() } else { c });
            upper = false;
        } else {
            upper = !out.is_empty();
        }
    }
    if out.is_empty() || out.starts_with(|c: char| c.is_ascii_digit()) {
        out.insert(0, '_');
    }
    if out.starts_with(crate::syntax::RESERVED_PREFIX) {
        out.insert(0, '_');
    }
    if crate::syntax::is_reserved(&out) {
        out.push('_');
    }
    out
}

/// Whether a value is the path of an object inside a component of a Blueprint of `package`: the
/// component's own template's, `...:Name_GEN_VARIABLE.Sub`, an Add Component node's,
/// `...:Name.Sub`, or the class default object's, `...Default__X_C:Name.Sub`.
fn own_subobject(package: &str, component: &str, value: &Value) -> bool {
    value
        .as_str()
        .filter(|s| s.starts_with(&format!("{package}.")))
        .and_then(|s| s.rsplit_once(':'))
        .and_then(|(_, inner)| inner.rsplit_once('.'))
        .is_some_and(|(outer, _)| outer == component || outer.strip_suffix("_GEN_VARIABLE") == Some(component))
}

fn find_own_subobject<'a>(package: &str, component: &str, value: &'a Value) -> Option<&'a str> {
    if own_subobject(package, component, value) {
        return value.as_str();
    }
    match value {
        Value::Array(items) => items.iter().find_map(|item| find_own_subobject(package, component, item)),
        Value::Object(map) => map.values().find_map(|v| find_own_subobject(package, component, v)),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn makes_up_names() {
        assert_eq!(invented("Get Localized Option"), "GetLocalizedOption");
        assert_eq!(invented("Options Values"), "OptionsValues");
        assert_eq!(invented("if"), "if_");
        assert_eq!(invented("in"), "in");
        assert_eq!(invented("2x"), "_2x");
        assert_eq!(invented("a-b"), "aB");
    }
}
