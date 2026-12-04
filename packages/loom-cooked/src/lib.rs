//! What `loom lift` reads: compiled Blueprints, structs and enums, as whatever holds them hands
//! them over. The editor's Convert to Loom writes it from the classes it has loaded, and a reader
//! of a shipped game's packages can write it from those. Loom defines every part of it here, so
//! a producer converts to this shape rather than loom reading anyone else's.
//!
//! What a producer must get right:
//!
//! - An object is named by its full path, as the editor names it: `/Script/Engine.Actor`,
//!   `/Game/Mods/X/BP_X.BP_X_C`, and for a function, `/Script/Engine.KismetMathLibrary:Add_IntInt`.
//!   Never a file, and never an index into a package.
//! - A class's, a component's or a widget's values hold at least what differs from its archetype:
//!   the parent class's defaults, or the component's or widget's class defaults. A struct's value
//!   holds at least its fields that differ, the same way. One equal to its default may be there
//!   too, where the producer has no defaults to compare with, as a reader of a cook has none: it
//!   costs a needless line in the source, nothing more.
//! - What only a cook keeps, such as `CookedPropertyGuids`, is left out.
//! - A function's bytecode is its statements in order, each at its offset in the function's
//!   script. Every jump is to the offset of a statement in the same function.

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value as Json;

/// The format's name, in every input's `format`.
pub const FORMAT: &str = "loom.cooked";
/// The version of the format this crate reads and writes.
pub const VERSION: u32 = 2;

/// The whole input: every asset lifted together, so each can use the others.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Input {
    pub format: String,
    pub version: u32,
    pub assets: Vec<Asset>,
}

impl Input {
    pub fn new(assets: Vec<Asset>) -> Input {
        Input { format: FORMAT.to_string(), version: VERSION, assets }
    }

    /// Reads an input, refusing another format or version.
    pub fn parse(text: &str) -> Result<Input, String> {
        // The format and version first, so another version is named as one rather than failing
        // on whatever field changed.
        #[derive(Deserialize)]
        struct Head {
            format: String,
            version: u32,
        }
        let head: Head = serde_json::from_str(text).map_err(|e| format!("not a {FORMAT} input: {e}"))?;
        if head.format != FORMAT {
            return Err(format!("a {} input, where {FORMAT} was expected", head.format));
        }
        if head.version != VERSION {
            return Err(format!("{FORMAT} version {}, where this loom reads version {VERSION}", head.version));
        }
        serde_json::from_str(text).map_err(|e| format!("not a {FORMAT} input: {e}"))
    }
}

/// One asset, by the path the editor names its package by, `/Game/Mods/X/Name`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
pub enum Asset {
    Struct(Struct),
    Enum(Enum),
    Blueprint(Box<Blueprint>),
}

impl Asset {
    pub fn path(&self) -> &str {
        match self {
            Asset::Struct(s) => &s.path,
            Asset::Enum(e) => &e.path,
            Asset::Blueprint(b) => &b.path,
        }
    }
}

/// Values by property name. Each is written as its type says (see [`Type`]):
///
/// - `bool`: true or false. Every integer: a number. `float` and `double`: a number.
/// - `string` and `name`: a string.
/// - `text`: its source string, or a [`Text`] where it has a key, namespace or string table.
/// - An enum, or a byte that holds one: the value's name, without the enum's, as `NewEnumerator1`
///   or `TG_PostPhysics`.
/// - An object, a class, a soft object or a soft class: its full path, or null for none.
/// - A struct: its fields that differ, by name. A user struct's fields go by their stored names,
///   as `Count_2_<32 hex digits>`. A struct the engine reads from text of its own and that has no
///   fields of its own the reflection shows, as `MovieSceneFrameRange`: that text, as a string.
/// - An array or a set: a JSON array. A map: a JSON array of `[key, value]` pairs.
/// - A fixed-size field, such as a C++ `int32 Cells[4]`: a JSON array of its items, in order. An
///   item may be null, and items may be left off the end, where each is at its default.
/// - An [`Type::Other`] type's value: whatever the producer has for it, which lift refuses by the
///   type's name.
/// - A property whose fields come from another asset: a JSON array of the fields it sets, each an
///   [`AssetField`]. A Niagara component's user parameter overrides are its
///   `TemplateParameterOverrides`, whose fields are the user parameters of the system its `Asset`
///   names. A cook keeps them only in the component's `OverrideParameters`, from which a producer
///   writes this property; it leaves `OverrideParameters` out.
pub type Values = BTreeMap<String, Json>;

/// A text that is more than its source string: a localized one, with its key and namespace, or
/// one from a string table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Text {
    Localized {
        source: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        key: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        namespace: Option<String>,
    },
    Table { table: String, key: String },
}

/// A struct a Blueprint declares.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Struct {
    pub path: String,
    /// Its fields, in order, by their stored names.
    pub fields: Vec<Property>,
    /// Each field's default, whole, by stored name.
    pub defaults: Values,
}

/// An enum a Blueprint declares.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Enum {
    pub path: String,
    /// Every value, in order, without the engine's `_MAX`.
    pub values: Vec<EnumValue>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct EnumValue {
    /// Its name without the enum's, as stored: `NewEnumerator0`.
    pub name: String,
    pub value: i64,
    /// The name the editor shows it by, its display name, when it has one: its source string, or
    /// a [`Text`] where it has a key, as one the enum editor gives is localizable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub label: Option<TextValue>,
}

/// A Blueprint class: an actor's, a widget's, an interface's or any other's.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Blueprint {
    pub path: String,
    /// Its generated class's name, `BP_X_C`.
    pub class: String,
    /// A widget Blueprint's class.
    pub widget: bool,
    /// The parent class's full path. `/Script/CoreUObject.Interface` makes it an interface.
    pub parent: String,
    /// The interfaces the class implements itself, by full path.
    pub interfaces: Vec<String>,
    /// The class's own variables.
    pub properties: Vec<Property>,
    /// Its defaults that differ from its parent's.
    pub defaults: Values,
    /// The components its construction script adds, in order.
    pub components: Vec<Component>,
    /// The templates of its Add Component nodes, each of which names one.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub component_templates: Vec<Component>,
    /// Every function the class compiled: its functions, its events' stubs, its event graph
    /// (`ExecuteUbergraph_<class>`) and its dispatchers' signatures (`<name>__DelegateSignature`).
    pub functions: Vec<Function>,
    /// A widget Blueprint's root widget.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub widget_tree: Option<Widget>,
    /// The objects its class binds events through, as the class's `DynamicBindingObjects` holds
    /// them, such as an `InputKeyDelegateBinding` for its input key events.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub dynamic_bindings: Vec<DynamicBinding>,
    /// A widget Blueprint's animations, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub animations: Vec<Animation>,
    /// A widget Blueprint's widgets' fields bound to what they read their values from, in the
    /// order of the class's `Bindings`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub widget_bindings: Vec<WidgetBinding>,
    /// The values the class holds that its compile copied from the Blueprint asset, by the
    /// asset's names for them, such as a widget Blueprint's
    /// `bCanCallInitializedWithoutPlayerContext`, as its Class Settings set it.
    #[serde(default, skip_serializing_if = "Values::is_empty")]
    pub settings: Values,
    /// The components it inherits that it sets values of, as the Components panel's Details set
    /// them on an inherited component, each by the variable that holds it: a native ancestor's,
    /// with what its default object's subobject sets, and a Blueprint ancestor's, with what its
    /// override sets over the template it inherits. Where each is attached is left out, as is a
    /// child actor component's template, which the engine makes from its child actor class.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub inherited_components: Vec<Component>,
}

/// A widget's field bound to a function of the class, or to a variable or a path through one, as
/// the class's `Bindings` holds it: `ObjectName` is `widget`, `PropertyName` is `field`, and
/// `SourcePath`'s segments' names are `path`. Its `Kind` is a function when the path ends in a
/// function, and its `FunctionName` that function's name, else none.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WidgetBinding {
    pub widget: String,
    pub field: String,
    pub path: Vec<String>,
}

/// A widget Blueprint's animation, as its `UWidgetAnimation` holds it: a movie scene, and the
/// widgets of the tree it animates, each with its tracks. The animation's own variable, of its
/// name, which the widget compiler makes, is in the class's properties too.
///
/// What the engine makes again or works out is left out: each object's `Signature`, a track's
/// `EvaluationField` and `EvaluationFieldGuid`, the animation's `CompiledData`, the movie scene's
/// `Possessables`, `ObjectBindings` and `Tracks`, which `bindings` gives, and a section's `Easing`
/// when it names only the section's own easing functions.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Animation {
    pub name: String,
    /// What its `MovieScene` sets that differs from a new one's, such as `PlaybackRange` and
    /// `DisplayRate`.
    pub values: Values,
    /// Each widget it animates, in the movie scene's order.
    pub bindings: Vec<AnimationBinding>,
}

/// A widget an animation animates, by its name in the tree, and the tracks that animate it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationBinding {
    pub widget: String,
    /// The widget of a named slot it animates the content of, as the binding's `SlotWidgetName`
    /// names it; none for the widget itself.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub slot_widget: Option<String>,
    pub tracks: Vec<AnimationTrack>,
}

/// A track of a movie scene, such as a `MovieSceneFloatTrack` of a property, with its sections.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationTrack {
    /// The track's class's full path.
    pub class: String,
    /// What it sets that differs from its class's defaults, such as its `PropertyBinding`.
    pub values: Values,
    pub sections: Vec<AnimationSection>,
}

/// A section of a track, such as a `MovieSceneFloatSection`, with its channels' keys among its
/// values, as its `FloatCurve`. A `MovieSceneFrameRange`, as its `SectionRange`, is written as the
/// engine writes one in text: each bound's kind and frame, `Inclusive:0:Exclusive:120001`, with an
/// open bound as `Open:0`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AnimationSection {
    /// The section's class's full path.
    pub class: String,
    pub values: Values,
}

/// One of a class's dynamic binding objects, which bind the events the class's nodes compile to,
/// each to what fires it: an input binding, such as `/Script/Engine.InputKeyDelegateBinding`,
/// binds each input event's function to its key or action. Its values are the object's
/// properties, all of them: an `InputKeyDelegateBinding`'s `InputKeyDelegateBindings`, each with
/// its `InputChord` (`Key` as `{"KeyName": "V"}`, `bShift`, `bCtrl`, `bAlt`, `bCmd`),
/// `InputKeyEvent` (`IE_Pressed`, `IE_Released`), `FunctionNameToBind`, `bConsumeInput`,
/// `bExecuteWhenPaused` and `bOverrideParentBinding`.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DynamicBinding {
    /// The binding object's class's full path.
    pub class: String,
    pub values: Values,
}

/// A component, or an Add Component node's template, with what it sets.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Component {
    /// The component's name, or the template's, which its Add Component node passes.
    pub name: String,
    /// Its class's full path.
    pub class: String,
    /// What it sets that differs from its class's defaults.
    pub values: Values,
    /// Its default subobjects, the objects its class's constructor makes inside it, each by the
    /// field of the component that holds it, with what it sets that differs from the subobject of
    /// the same name in the component's archetype, written as `values` is. Each field that holds
    /// one has an entry, even one that sets nothing. Where `values` gives that field too, its
    /// value is the subobject's own path, which the constructor gives it already.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub subobjects: BTreeMap<String, Values>,
    /// The component a construction script's component hangs under: one of the Blueprint's own,
    /// as its parent node's `ChildNodes` holds it, or one the class inherits, as the node's
    /// `ParentComponentOrVariableName` names it; none for a root. The construction script's
    /// components come in the order its `AllNodes` holds them, the order they were added in.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub parent: Option<String>,
}

/// A field of a property whose fields come from another asset, such as one user parameter a
/// Niagara component overrides, as an item of the property's value (see [`Values`]).
///
/// The type is the field's as the asset declares it, by full path. A Niagara parameter's is one of
/// these, each value written as shown:
///
/// - `/Script/Niagara.NiagaraFloat` and `/Script/Niagara.NiagaraInt32`: a number.
/// - `/Script/Niagara.NiagaraBool`: true or false.
/// - `/Script/CoreUObject.Vector2f`, `Vector3f`, `Vector4f`, `Quat4f` and `LinearColor`, and
///   `/Script/Niagara.NiagaraPosition`: an object of their fields by name, `{"R": 1.0, "G": 0.25,
///   "B": 0.0, "A": 1.0}`.
/// - An enum's path: its value as a number.
/// - An object's class, such as `/Script/Engine.StaticMesh`: the object's full path, or null for
///   none.
/// - A data interface, any `/Script/Niagara.NiagaraDataInterface…`: the object the component owns
///   for it, as `{"class": "<its class's path>", "values": {...}}`, its values what it sets that
///   its class's defaults don't, as a component's are written, leaving out its `MergeId`, the
///   editor's identity for the object.
///
/// Lift refuses any other type.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AssetField {
    /// Its name as the asset keeps it. A Niagara parameter's is in its namespace,
    /// `User.FairyColor`.
    pub name: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub value: Json,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Widget {
    pub name: String,
    /// Its class's full path.
    pub class: String,
    /// What it sets that differs from its class's defaults, other than its slots.
    pub values: Values,
    /// A panel's children, in order.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub slots: Vec<Slot>,
    /// A user widget's named slots that hold a widget of the tree, each by its name, as the
    /// instance's `NamedSlotBindings` binds them. Its values leave `NamedSlotBindings` out.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub named_slots: Vec<NamedSlot>,
}

/// A user widget's named slot, by name, with the widget of the tree put in it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NamedSlot {
    pub name: String,
    pub content: Widget,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Slot {
    /// The slot's class's full path, `/Script/UMG.CanvasPanelSlot`.
    pub class: String,
    /// What the slot sets that differs from its class's defaults, other than its content.
    pub values: Values,
    pub content: Widget,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Function {
    pub name: String,
    /// A pure function, with no exec pins.
    #[serde(default, skip_serializing_if = "is_false")]
    pub pure: bool,
    /// Callable where its object is only read.
    #[serde(default, skip_serializing_if = "is_false")]
    pub constant: bool,
    #[serde(default, skip_serializing_if = "is_false")]
    pub is_static: bool,
    /// An event, or the stub of one.
    #[serde(default, skip_serializing_if = "is_false")]
    pub event: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub access: Option<Access>,
    /// It overrides a parent class's function.
    #[serde(default, skip_serializing_if = "is_false")]
    pub overrides: bool,
    /// Its parameters, in order, then its locals.
    pub properties: Vec<Property>,
    /// Its statements; none for a function with no body.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytecode: Option<Vec<Statement>>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Access {
    Private,
    Protected,
}

/// A variable, a field, a parameter or a local.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Property {
    pub name: String,
    #[serde(rename = "type")]
    pub ty: Type,
    /// How a function's parameter is passed; none for anything that is not a parameter.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub param: Option<Param>,
    /// A parameter passed by reference that the function may not change: the editor's Const
    /// beside Pass-by-Reference, the property's `CPF_ConstParm`. Only a `ref` parameter is one,
    /// and a call passes it as it passes an input.
    #[serde(default, skip_serializing_if = "is_false")]
    pub constant: bool,
    /// A variable each instance can set in the Details panel.
    #[serde(default, skip_serializing_if = "is_false")]
    pub editable: bool,
    /// A variable a node that makes an object of its class gives a pin of its own, as Spawn
    /// Actor from Class and Create Widget do: the editor's Expose on Spawn, the property's
    /// `CPF_ExposeOnSpawn`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub expose_on_spawn: bool,
    /// A variable no graph may set: the editor's Blueprint Read Only, the property's
    /// `CPF_BlueprintReadOnly`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub read_only: bool,
    /// A variable whose value is never saved, so each object starts from the class's default:
    /// the editor's Transient, the property's `CPF_Transient`.
    #[serde(default, skip_serializing_if = "is_false")]
    pub transient: bool,
    /// A fixed-size field's number of items.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dim: Option<u32>,
    /// An input parameter's default, which a call that leaves the parameter out passes, as a
    /// value of its type is written in `defaults`. None when it has none, or when the producer
    /// can't read it, as a cooked package doesn't keep it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub default: Option<Json>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Param {
    In,
    /// The caller's own variable, which the function may change.
    Ref,
    Out,
    Return,
}

/// A property's type. A class, a struct, an enum or a function is named by its full path.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Type {
    Bool,
    /// A byte, holding an enum's value when it names one.
    Byte {
        #[serde(default, skip_serializing_if = "Option::is_none")]
        enumeration: Option<String>,
    },
    Int,
    Int64,
    /// An integer of a width Blueprints have no type for: `int8`, `int16`, `uint16`, `uint32`,
    /// `uint64`.
    Sized { width: String },
    Float,
    Double,
    String,
    Name,
    Text,
    Enum { enumeration: String },
    Object { class: String },
    WeakObject { class: String },
    Class { meta: String },
    SoftObject { class: String },
    SoftClass { meta: String },
    Interface { class: String },
    Struct { structure: String },
    Array { item: Box<Type> },
    Set { item: Box<Type> },
    Map { key: Box<Type>, value: Box<Type> },
    /// A single delegate, taking what its signature function takes.
    Delegate { signature: String },
    /// A dispatcher, taking what its signature function takes.
    Dispatcher { signature: String },
    /// Any other type, by the engine's name for it, such as `FieldPathProperty`.
    Other { engine: String },
}

/// A property an expression reads or sets: one of a function's, a class's or a struct's.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Variable {
    /// The class, struct or function that declares it.
    pub owner: String,
    pub name: String,
    /// The property itself. A producer may leave it out for one declared outside the input, such
    /// as a native struct's field or another mod's Blueprint's member, which lift finds by its
    /// owner and name.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub property: Option<Property>,
}

/// One of a function's statements, at its offset in the function's script.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Statement {
    pub at: u32,
    #[serde(flatten)]
    pub expr: Expr,
}

/// An expression of the Blueprint VM, as its compiler wrote it. Each mirrors an `EX_` token of
/// the engine's, as named; tokens that differ only in how the VM stores their operand share one.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "token")]
pub enum Expr {
    // Flow.
    /// `EX_Jump`.
    Jump { to: u32 },
    /// `EX_JumpIfNot`.
    JumpIfNot { condition: Box<Expr>, to: u32 },
    /// `EX_PushExecutionFlow`: where the flow goes on once a later pop reaches it.
    PushExecutionFlow { to: u32 },
    /// `EX_PopExecutionFlow`.
    PopExecutionFlow,
    /// `EX_PopExecutionFlowIfNot`.
    PopExecutionFlowIfNot { condition: Box<Expr> },
    /// `EX_ComputedJump`: to the offset the expression gives.
    ComputedJump { offset: Box<Expr> },
    /// `EX_Return`.
    Return,
    /// `EX_EndOfScript`.
    EndOfScript,
    /// `EX_Nothing`, and the debugger's `EX_Tracepoint`, `EX_WireTracepoint` and
    /// `EX_InstrumentationEvent`, which do nothing when run.
    Nothing,

    // Assignment.
    /// `EX_Let` and its kinds: `EX_LetBool`, `EX_LetObj`, `EX_LetWeakObjPtr`, `EX_LetDelegate`,
    /// `EX_LetMulticastDelegate`.
    Let { variable: Box<Expr>, value: Box<Expr> },
    /// `EX_LetValueOnPersistentFrame`: one of the event graph's locals, from an event's stub.
    LetOnPersistentFrame { variable: Variable, value: Box<Expr> },
    /// `EX_SetArray`.
    SetArray { array: Box<Expr>, items: Vec<Expr> },
    /// `EX_SetSet`.
    SetSet { set: Box<Expr>, items: Vec<Expr> },
    /// `EX_SetMap`.
    SetMap { map: Box<Expr>, entries: Vec<(Expr, Expr)> },

    // Delegates.
    /// `EX_BindDelegate`: the object's function of that name, into the delegate.
    BindDelegate { delegate: Box<Expr>, object: Box<Expr>, function: String },
    /// `EX_AddMulticastDelegate`.
    AddMulticastDelegate { dispatcher: Box<Expr>, delegate: Box<Expr> },
    /// `EX_RemoveMulticastDelegate`.
    RemoveMulticastDelegate { dispatcher: Box<Expr>, delegate: Box<Expr> },
    /// `EX_ClearMulticastDelegate`.
    ClearMulticastDelegate { dispatcher: Box<Expr> },
    /// `EX_CallMulticastDelegate`: broadcasts the dispatcher.
    CallMulticastDelegate { signature: String, dispatcher: Box<Expr>, args: Vec<Expr> },

    // Calls.
    /// `EX_FinalFunction`, `EX_LocalFinalFunction` and `EX_CallMath`: the function at that path.
    Call { function: String, args: Vec<Expr> },
    /// `EX_VirtualFunction` and `EX_LocalVirtualFunction`: the function of that name on the
    /// object the call is made on.
    VirtualCall { function: String, args: Vec<Expr> },

    // Places.
    /// `EX_LocalVariable`.
    Local { variable: Variable },
    /// `EX_LocalOutVariable`: an out parameter.
    LocalOut { variable: Variable },
    /// `EX_InstanceVariable`: a member of the object.
    Instance { variable: Variable },
    /// `EX_DefaultVariable`: a member of the class's defaults.
    Default { variable: Variable },
    /// `EX_Context` and `EX_ClassContext`: `member`, a variable or a call, on the object.
    /// `EX_Context_FailSilent` is the same, doing nothing when the object is none.
    Context { object: Box<Expr>, member: Box<Expr>, fail_silent: bool },
    /// `EX_InterfaceContext`.
    InterfaceContext { value: Box<Expr> },
    /// `EX_StructMemberContext`: a field of a struct value.
    StructMember { variable: Variable, value: Box<Expr> },
    /// `EX_ArrayGetByRef`.
    ArrayGetByRef { array: Box<Expr>, index: Box<Expr> },
    /// `EX_Self`.
    #[serde(rename = "Self")]
    SelfObject,

    // Constants.
    /// `EX_IntConst`, `EX_Int64Const`, `EX_UInt64Const`, `EX_IntZero` and `EX_IntOne`. A `uint64`
    /// above the greatest `int64` is [`Expr::Unsupported`].
    Int { value: i64 },
    /// `EX_ByteConst` and `EX_IntConstByte`.
    Byte { value: u8 },
    /// `EX_FloatConst` and `EX_DoubleConst`.
    Float { value: f64 },
    /// `EX_True` and `EX_False`.
    Bool { value: bool },
    /// `EX_BitFieldConst`.
    BitField { value: bool },
    /// `EX_StringConst` and `EX_UnicodeStringConst`.
    String { value: String },
    /// `EX_NameConst`.
    Name { value: String },
    /// `EX_TextConst`: its source string, or a [`Text`] where it has a key, namespace or string
    /// table.
    Text { value: TextValue },
    /// `EX_ObjectConst`: the object at that path.
    Object { path: String },
    /// `EX_NoObject`.
    NoObject,
    /// `EX_NoInterface`.
    NoInterface,
    /// `EX_StructConst`: every field, in order.
    StructConst { structure: String, fields: Vec<Expr> },
    /// `EX_VectorConst`.
    Vector { x: f64, y: f64, z: f64 },
    /// `EX_RotationConst`.
    Rotator { pitch: f64, yaw: f64, roll: f64 },
    /// `EX_TransformConst`, its rotation a quaternion, `[x, y, z, w]`.
    Transform { rotation: [f64; 4], translation: [f64; 3], scale: [f64; 3] },
    /// `EX_ArrayConst`.
    ArrayConst { items: Vec<Expr> },
    /// `EX_SetConst`.
    SetConst { items: Vec<Expr> },
    /// `EX_MapConst`.
    MapConst { entries: Vec<(Expr, Expr)> },
    /// `EX_SkipOffsetConst`: an offset in the function's script.
    SkipOffset { to: u32 },

    // Conversions.
    /// `EX_Cast`.
    Cast { conversion: Conversion, value: Box<Expr> },
    /// `EX_DynamicCast`: the object if it is of the class, else none.
    DynamicCast { class: String, value: Box<Expr> },
    /// `EX_MetaCast`: the class if it is the class or a subclass, else none.
    MetaCast { class: String, value: Box<Expr> },
    /// `EX_ObjToInterfaceCast`.
    ObjectToInterface { interface: String, value: Box<Expr> },
    /// `EX_CrossInterfaceCast`.
    CrossInterface { interface: String, value: Box<Expr> },
    /// `EX_InterfaceToObjCast`.
    InterfaceToObject { class: String, value: Box<Expr> },

    // Choice.
    /// `EX_SwitchValue`.
    Switch { index: Box<Expr>, cases: Vec<(Expr, Expr)>, default: Box<Expr> },

    /// Any other token, by the engine's name, such as `EX_Assert`, which lift refuses.
    Unsupported { engine: String },
}

/// A text constant's value: its source string alone, or with its key and namespace or table.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum TextValue {
    Source(String),
    Text(Text),
}

impl TextValue {
    /// What a source writes: the source string, or none for a string table's.
    pub fn source(&self) -> Option<&str> {
        match self {
            TextValue::Source(s) | TextValue::Text(Text::Localized { source: s, .. }) => Some(s),
            TextValue::Text(Text::Table { .. }) => None,
        }
    }
}

/// `EX_Cast`'s conversion.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Conversion {
    ObjectToInterface,
    ObjectToBool,
    InterfaceToBool,
    DoubleToFloat,
    FloatToDouble,
}

fn is_false(b: &bool) -> bool {
    !*b
}
