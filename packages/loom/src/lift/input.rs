//! Reading the input's (`loom_cooked`) properties and the paths it names objects by.

use anyhow::Result;

use loom_cooked::{Param, Property, Type};

/// For a function's path, `/Script/Engine.KismetMathLibrary:Add_IntInt`, the class's path and the
/// function's name.
pub fn split_function(path: &str) -> Result<(&str, &str)> {
    path.split_once(':').ok_or_else(|| refusal!(Unexpected, "{path} where a function should be"))
}

/// Whether an object's path is in one of the engine's or the game's C++ modules.
pub fn from_script(path: &str) -> bool {
    path.starts_with("/Script/")
}

/// The object's name, the last part of its path: `/Game/X/BP_X.Default__BP_X_C` is
/// `Default__BP_X_C`.
pub fn object_name(path: &str) -> &str {
    path.rsplit(['.', ':']).next().unwrap_or(path)
}

/// Whether a value is one only a cook keeps, which a producer leaves out and lift skips where one
/// turns up.
pub fn cook_only(field: &str) -> bool {
    field == "CookedPropertyGuids"
}

/// A property's type, as the lifter reads it.
#[derive(Debug, Clone, PartialEq)]
pub enum PropTy {
    Bool,
    Byte,
    Int,
    Int64,
    /// A double, Loom's `float`.
    Float,
    /// A 32-bit float, Loom's `float32`: a `FloatProperty`.
    Float32,
    Str,
    Name,
    Text,
    Object(String),
    Class(String),
    SoftObject(String),
    SoftClass(String),
    Interface(String),
    Struct(String),
    Enum(String),
    Array(Box<PropTy>),
    Set(Box<PropTy>),
    Map(Box<PropTy>, Box<PropTy>),
    Delegate,
    MulticastDelegate,
}

impl PropTy {
    pub fn of(ty: &Type) -> Result<PropTy> {
        let inner = |t: &Type| -> Result<Box<PropTy>> { Ok(Box::new(PropTy::of(t)?)) };
        Ok(match ty {
            Type::Bool => PropTy::Bool,
            Type::Byte { enumeration: Some(e) } => PropTy::Enum(e.clone()),
            Type::Byte { enumeration: None } => PropTy::Byte,
            Type::Enum { enumeration } => PropTy::Enum(enumeration.clone()),
            Type::Int => PropTy::Int,
            Type::Int64 => PropTy::Int64,
            Type::Sized { width } => not_yet!("a property of type {width}"),
            Type::Float => PropTy::Float32,
            Type::Double => PropTy::Float,
            Type::String => PropTy::Str,
            Type::Name => PropTy::Name,
            Type::Text => PropTy::Text,
            Type::Object { class } | Type::WeakObject { class } => PropTy::Object(class.clone()),
            Type::Class { meta } => PropTy::Class(meta.clone()),
            Type::SoftObject { class } => PropTy::SoftObject(class.clone()),
            Type::SoftClass { meta } => PropTy::SoftClass(meta.clone()),
            Type::Interface { class } => PropTy::Interface(class.clone()),
            Type::Struct { structure } => PropTy::Struct(structure.clone()),
            Type::Array { item } => PropTy::Array(inner(item)?),
            Type::Set { item } => PropTy::Set(inner(item)?),
            Type::Map { key, value } => PropTy::Map(inner(key)?, inner(value)?),
            Type::Delegate { .. } => PropTy::Delegate,
            Type::Dispatcher { .. } => PropTy::MulticastDelegate,
            Type::Other { engine } => not_yet!("a property of type {engine}"),
        })
    }
}

/// A property of a class or a function: its name, its type, and how it is passed when it is a
/// parameter.
#[derive(Debug, Clone)]
pub struct Prop {
    pub name: String,
    pub ty: PropTy,
    pub param: Option<Param>,
    pub editable: bool,
    /// Given on its own pin by a node that makes an object of its class.
    pub exposed: bool,
    /// Set by no graph.
    pub read_only: bool,
    /// Never saved.
    pub transient: bool,
}

impl Prop {
    pub fn of(p: &Property) -> Result<Prop> {
        Ok(Prop { name: p.name.clone(), ty: PropTy::of(&p.ty)?, param: p.param, editable: p.editable, exposed: p.expose_on_spawn, read_only: p.read_only, transient: p.transient })
    }

    /// Whether it is one of a function's parameters, rather than a local.
    pub fn is_param(&self) -> bool {
        self.param.is_some()
    }
}

/// The name a user-defined struct's field is shown by: `Id_2_<guid>` is `Id`.
pub fn field_name(cooked: &str) -> &str {
    let mut parts = cooked.rsplitn(3, '_');
    let (Some(guid), Some(index), Some(name)) = (parts.next(), parts.next(), parts.next()) else { return cooked };
    if guid.len() == 32 && guid.chars().all(|c| c.is_ascii_hexdigit()) && index.chars().all(|c| c.is_ascii_digit()) {
        name
    } else {
        cooked
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_references() {
        assert_eq!(split_function("/Script/Engine.KismetStringLibrary:Concat_StrStr").unwrap(), ("/Script/Engine.KismetStringLibrary", "Concat_StrStr"));
        assert!(split_function("/Game/Mods/A/BP_B.BP_B_C").is_err());
        assert_eq!(object_name("/Game/Mods/A/BP_B.Default__BP_B_C"), "Default__BP_B_C");
        assert!(from_script("/Script/Engine.Actor"));
        assert!(!from_script("/Game/Mods/A/BP_B.BP_B_C"));
    }

    #[test]
    fn reads_field_names() {
        assert_eq!(field_name("Id_2_EACC536440B989E761A1A387817609BD"), "Id");
        assert_eq!(field_name("Max_Value_12_EACC536440B989E761A1A387817609BD"), "Max_Value");
        assert_eq!(field_name("Plain"), "Plain");
        assert_eq!(field_name("A_1_B"), "A_1_B");
    }
}
