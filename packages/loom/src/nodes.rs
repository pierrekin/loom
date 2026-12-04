//! The editor's nodes Loom builds, each as one definition that Loom works from end to end:
//! lowering makes the node and names its pins only through it, the plugin builds the node from the
//! class, properties and pins it names, and the lifter reads a built-in's node back through it. A
//! pin a definition names is one Loom builds; one it lists as missing is one it cannot yet.
//! `cargo xtask inventory` lists the editor's nodes and their pins into `tests/inventory/`, and
//! the tests below check each definition against them.
//!
//! A [`Node`] is the node itself. A [`Builtin`] is a built-in a source calls to make one, which
//! lowering builds from its arguments and the lifter reads back from the call the node compiles
//! to. A node that syntax makes, such as the branch of an `if`, has no built-in: the lowering of
//! that syntax makes it through its [`Node`].

use std::collections::BTreeMap;

use crate::ops::{NodeKind, PinValue};

/// A node of the editor's, as the plugin's generic builder makes it: one of `class`, with each of
/// `properties`, its own, set from text, then each of `reshape`, a pin, given a value as picking
/// it in the editor does.
pub struct Node {
    pub class: &'static str,
    /// The node's own properties lowering sets.
    pub properties: &'static [&'static str],
    /// The pins lowering sets to reshape the node, such as the class it makes.
    pub reshape: &'static [&'static str],
    /// The input pins a source gives, other than the flow of execution in.
    pub inputs: &'static [&'static str],
    /// The output pins lowering reads or runs on.
    pub outputs: &'static [&'static str],
    /// Input pins a source cannot give yet, and why.
    pub missing: &'static [(&'static str, &'static str)],
    /// Input pins the node makes for itself once reshaped, rather than pins it always has: what
    /// makes them.
    pub made_inputs: Option<&'static str>,
    /// A step of the plugin's own, by name, that finishes the node after its properties and
    /// reshaping pins, for what the node cannot be told as data. The plugin's table of them is
    /// `Finishes` in `LoomApplier.cpp`, which a test below reads.
    pub finish: Option<&'static str>,
    /// Code of the plugin's own that builds the node, by name, for a node that needs more than
    /// the generic builder: one that finds or declares things in the graph, or is given what it
    /// is made of only once linked. It is the op's kind, and lowering makes the node with the op
    /// in [`Node::handled`].
    pub handler: Option<&'static str>,
}

/// A node op made through its definition, which is the only way lowering can make one.
pub struct Made(NodeKind);

impl Made {
    pub fn kind(self) -> NodeKind {
        self.0
    }
}

impl Node {
    /// The op that makes the node, with each property and reshaping pin given its value. A name
    /// the definition does not declare is a mistake in Loom.
    pub fn make(&'static self, properties: &[(&str, String)], reshape: &[(&str, String)]) -> Made {
        assert!(self.handler.is_none(), "{} is built by the plugin's {:?}, not the generic builder", self.class, self.handler);
        for (name, _) in properties {
            assert!(self.properties.contains(name), "{} has no property {name} in its definition", self.class);
        }
        for (name, _) in reshape {
            assert!(self.reshape.contains(name), "{} reshapes no pin {name} in its definition", self.class);
        }
        Made(NodeKind::Generic {
            class: self.class.into(),
            finish: self.finish.map(String::from),
            properties: properties.iter().map(|(n, v)| (n.to_string(), v.clone())).collect::<BTreeMap<_, _>>(),
            reshape: reshape.iter().map(|(pin, value)| PinValue { pin: pin.to_string(), value: value.clone() }).collect(),
        })
    }

    /// The op for a node the plugin builds with its own code, whose kind must be the definition's
    /// handler. Any other is a mistake in Loom.
    pub fn handled(&'static self, kind: NodeKind) -> Made {
        let name = serde_json::to_value(&kind).expect("a node op serializes")["kind"].as_str().map(String::from);
        assert_eq!(name.as_deref(), self.handler, "{} is built by its handler, not by a {name:?} op", self.class);
        Made(kind)
    }

    /// One of its pins, which the definition must declare. A name it does not is a mistake in Loom.
    pub fn pin(&self, name: &str) -> &'static str {
        self.inputs.iter().chain(self.outputs).chain(self.reshape).copied().find(|p| *p == name)
            .unwrap_or_else(|| panic!("{} has no pin {name} in its definition", self.class))
    }

    /// One of the input pins the node makes for itself, such as a pin for a name in a pattern.
    pub fn made_pin(&self, name: &str) -> String {
        assert!(self.made_inputs.is_some(), "{} makes no pins of its own in its definition", self.class);
        name.to_string()
    }

    /// Whether an op makes this node.
    pub fn made_by(&self, kind: &NodeKind) -> bool {
        matches!(kind, NodeKind::Generic { class, .. } if class == self.class)
    }
}

/// A built-in a source calls to make a node.
pub struct Builtin {
    /// Its name in a source.
    pub name: &'static str,
    pub node: &'static Node,
    /// Its arguments, in order, each given to a pin.
    pub args: &'static [Arg],
    /// The pin the node gives its value on.
    pub result: &'static str,
    /// What the node compiles to: a call of this function, `<class path>:<name>`, whose inputs
    /// are the arguments, in order.
    pub compiles_to: &'static str,
}

/// An argument of a built-in, and the pin it is given to.
pub struct Arg {
    pub pin: &'static str,
    /// The argument's name in the reference.
    pub name: &'static str,
    pub kind: ArgKind,
    /// Whether a call may leave it out, which leaves the pin as the node has it.
    pub optional: bool,
}

pub enum ArgKind {
    /// A class written out, of `base` or a subclass and of none of `refused`, which the pin is set
    /// to as the editor's class picker sets it, retyping the node. The node's value is of that
    /// class.
    Class { base: &'static str, refused: &'static [Refused] },
    /// A value, given to the pin as to any input, of this class or a subclass.
    Object(&'static str),
    /// A value of this type, as the type dump writes one, such as `struct:/Script/CoreUObject.Transform`,
    /// given to the pin as to any input.
    Value(&'static str),
}

/// A class a class argument may not be, or a subclass of it, and what to say of one.
pub struct Refused {
    pub class: &'static str,
    pub why: &'static str,
}

const OBJECT: &str = "/Script/CoreUObject.Object";
const ACTOR: &str = "/Script/Engine.Actor";
const USER_WIDGET: &str = "/Script/UMG.UserWidget";
const PLAYER_CONTROLLER: &str = "/Script/Engine.PlayerController";

/// Runs "then" when the bool on "Condition" is true, and "else" when it is not.
pub const BRANCH: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_IfThenElse",
    properties: &[],
    reshape: &[],
    inputs: &["Condition"],
    outputs: &["then", "else"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: None,
};

/// This object, on "self".
pub const SELF: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_Self",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &["self"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: None,
};

/// The item of the array on "Array" at the index on "Dimension 1", on "Output". Pure.
pub const ARRAY_GET: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_GetArrayItem",
    properties: &[],
    reshape: &[],
    inputs: &["Array", "Dimension 1"],
    outputs: &["Output"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: None,
};

/// Looks up the row of the data table on "DataTable" named on "RowName": "then" runs when it is
/// found, with the row on "ReturnValue", whose struct is what that pin is linked to, and
/// "RowNotFound" when it is not.
pub const DATA_TABLE_ROW: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_GetDataTableRow",
    properties: &[],
    reshape: &[],
    inputs: &["DataTable", "RowName"],
    outputs: &["then", "RowNotFound", "ReturnValue"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: None,
};

/// A value of the node's `Enum`, given on its "Enum" pin, on "ReturnValue". Pure.
pub const ENUM_LITERAL: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_EnumLiteral",
    properties: &["Enum"],
    reshape: &[],
    inputs: &["Enum"],
    outputs: &["ReturnValue"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: None,
};

/// The value of the node's `Enum` that the byte on "Byte" stands for, on "ReturnValue". Unless
/// `bSafe`, whether the enum names it or not. Pure.
pub const BYTE_TO_ENUM: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_CastByteToEnum",
    properties: &["Enum", "bSafe"],
    reshape: &[],
    inputs: &["Byte"],
    outputs: &["ReturnValue"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: None,
};

/// The object on "Object" if it is of the node's `TargetType`, or implements it, and none
/// otherwise, on "Result". Pure. The plugin finds "Result" as the cast's result pin, which the
/// node names after the class.
pub const CAST: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_DynamicCast",
    properties: &["TargetType"],
    reshape: &[],
    inputs: &["Object"],
    outputs: &["Result"],
    missing: &[],
    made_inputs: None,
    finish: Some("pure"),
    handler: None,
};

/// The class on "Class" if it is the node's `TargetType` or a subclass, and none otherwise, on
/// "Result", found as a cast's is. Pure.
pub const CLASS_CAST: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_ClassDynamicCast",
    properties: &["TargetType"],
    reshape: &[],
    inputs: &["Class"],
    outputs: &["Result"],
    missing: &[],
    made_inputs: None,
    finish: Some("pure"),
    handler: None,
};

/// The engine's subsystem of the node's `CustomClass`, on "ReturnValue", which the plugin finds
/// as the node's result pin. Pure.
pub const ENGINE_SUBSYSTEM: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_GetEngineSubsystem",
    properties: &["CustomClass"],
    reshape: &[],
    inputs: &[],
    outputs: &["ReturnValue"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: None,
};

/// The editor's subsystem of the node's `CustomClass`, as [`ENGINE_SUBSYSTEM`] gives the engine's.
pub const EDITOR_SUBSYSTEM: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_GetEditorSubsystem",
    properties: &["CustomClass"],
    reshape: &[],
    inputs: &[],
    outputs: &["ReturnValue"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: None,
};

/// The text on "Format" with each `{name}` in it replaced by the value on the input pin of that
/// name, on "Result". Pure.
pub const FORMAT_TEXT: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_FormatText",
    properties: &[],
    reshape: &["Format"],
    inputs: &[],
    outputs: &["Result"],
    missing: &[],
    made_inputs: Some("a pin for each {name} in the pattern"),
    finish: None,
    handler: None,
};

/// The function graph's own entry node, which the editor made with the graph: its parameters are its outputs.
pub const ENTRY: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_FunctionEntry",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &["then"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: Some("entry"),
};
/// An override of an event a class declares, with an output pin per parameter.
pub const EVENT: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_Event",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &["then"],
    missing: &[],
    made_inputs: Some("the event's parameters"),
    finish: None,
    handler: Some("event"),
};
/// A custom event of the Blueprint's own, with an output pin per parameter.
pub const CUSTOM_EVENT: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_CustomEvent",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &["then"],
    missing: &[],
    made_inputs: Some("the event's parameters"),
    finish: None,
    handler: Some("custom_event"),
};
/// A call of a function, or of an array's function through the array library's own node, with a pin per parameter.
pub const CALL: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_CallFunction",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &["then", "ReturnValue"],
    missing: &[],
    made_inputs: Some("the function's parameters"),
    finish: None,
    handler: Some("call"),
};
/// A call of an interface's function on the object on "self", which does nothing on one that does not implement it.
pub const MESSAGE: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_Message",
    properties: &[],
    reshape: &[],
    inputs: &["self"],
    outputs: &["then", "ReturnValue"],
    missing: &[],
    made_inputs: Some("the function's parameters"),
    finish: None,
    handler: Some("message"),
};
/// The parent class's own version of the function being overridden.
pub const CALL_PARENT: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_CallParentFunction",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &["then", "ReturnValue"],
    missing: &[],
    made_inputs: Some("the function's parameters"),
    finish: None,
    handler: Some("call_parent"),
};
/// Reads a variable, on a pin named after it.
pub const GET: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_VariableGet",
    properties: &[],
    reshape: &[],
    inputs: &["self"],
    outputs: &[],
    missing: &[],
    made_inputs: Some("the variable's pin"),
    finish: None,
    handler: Some("get"),
};
/// Sets a variable from the pin named after it.
pub const SET: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_VariableSet",
    properties: &[],
    reshape: &[],
    inputs: &["self"],
    outputs: &["then"],
    missing: &[],
    made_inputs: Some("the variable's pin"),
    finish: None,
    handler: Some("set"),
};
/// Returns from the function, with a pin per output.
pub const RESULT: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_FunctionResult",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &[],
    missing: &[],
    made_inputs: Some("the function's outputs"),
    finish: None,
    handler: Some("result"),
};
/// Splits a struct into a pin per field.
pub const BREAK: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_BreakStruct",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &[],
    missing: &[],
    made_inputs: Some("the struct's fields"),
    finish: None,
    handler: Some("break"),
};
/// Makes a struct from a pin per field.
pub const MAKE: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_MakeStruct",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &[],
    missing: &[],
    made_inputs: Some("the struct's fields"),
    finish: None,
    handler: Some("make"),
};
/// Whether the values of an enum on "A" and "B" are equal, on "ReturnValue", with both pins typed as the enum when made. Pure.
pub const ENUM_EQUAL: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_EnumEquality",
    properties: &[],
    reshape: &[],
    inputs: &["A", "B"],
    outputs: &["ReturnValue"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: Some("enum_equal"),
};
/// Sets fields of the struct linked to "StructRef", in place, from a pin per field.
pub const SET_FIELDS: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_SetFieldsInStruct",
    properties: &[],
    reshape: &[],
    inputs: &["StructRef"],
    outputs: &["then"],
    missing: &[],
    made_inputs: Some("the fields it sets"),
    finish: None,
    handler: Some("set_fields"),
};
/// An event bound to a dispatcher of one of the Blueprint's components, with an output pin per parameter.
pub const BOUND_EVENT: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_ComponentBoundEvent",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &["then"],
    missing: &[],
    made_inputs: Some("the dispatcher's parameters"),
    finish: None,
    handler: Some("bound_event"),
};
/// A delegate to a function of the object on "self", given its function once linked to what it feeds.
pub const DELEGATE: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_CreateDelegate",
    properties: &[],
    reshape: &[],
    inputs: &["self"],
    outputs: &["OutputDelegate"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: Some("delegate"),
};
/// Binds the delegate on "Delegate" to a dispatcher.
pub const ADD_DELEGATE: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_AddDelegate",
    properties: &[],
    reshape: &[],
    inputs: &["self", "Delegate"],
    outputs: &["then"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: Some("add_delegate"),
};
/// Unbinds the delegate on "Delegate" from a dispatcher.
pub const REMOVE_DELEGATE: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_RemoveDelegate",
    properties: &[],
    reshape: &[],
    inputs: &["self", "Delegate"],
    outputs: &["then"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: Some("remove_delegate"),
};
/// Unbinds everything bound to a dispatcher.
pub const CLEAR_DELEGATE: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_ClearDelegate",
    properties: &[],
    reshape: &[],
    inputs: &["self"],
    outputs: &["then"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: Some("clear_delegate"),
};
/// Calls everything bound to the Blueprint's dispatcher, with a pin per parameter.
pub const BROADCAST: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_CallDelegate",
    properties: &[],
    reshape: &[],
    inputs: &[],
    outputs: &["then"],
    missing: &[],
    made_inputs: Some("the dispatcher's parameters"),
    finish: None,
    handler: Some("broadcast"),
};
/// Adds a component of a class to this actor, from a template the Blueprint holds, at the
/// transform on "RelativeTransform", attached by hand when "bManualAttachment" says so, on
/// "ReturnValue".
pub const ADD_COMPONENT: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_AddComponent",
    properties: &[],
    reshape: &[],
    inputs: &["RelativeTransform", "bManualAttachment", "self"],
    outputs: &["then", "ReturnValue"],
    missing: &[
        ("PointerIndex", "a pin some component classes add to the node, which add_component has no argument for"),
        ("VirtualUserIndex", "a pin some component classes add to the node, which add_component has no argument for"),
    ],
    made_inputs: None,
    finish: None,
    handler: Some("add_component"),
};

/// Creates a widget of the class on "Class", owned by the player on "OwningPlayer", on
/// "ReturnValue", with a pin of its own for each property its class exposes on spawn, which it
/// compiles to a set by name of after the call of `Create`.
pub const CREATE_WIDGET_NODE: Node = Node {
    class: "/Script/UMGEditor.K2Node_CreateWidget",
    properties: &[],
    reshape: &["Class"],
    inputs: &["OwningPlayer"],
    outputs: &["then", "ReturnValue"],
    missing: &[],
    made_inputs: Some("the properties its class exposes on spawn"),
    finish: None,
    handler: None,
};

pub const CONSTRUCT_NODE: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_GenericCreateObject",
    properties: &[],
    reshape: &["Class"],
    // The node calls its outer pin self.
    inputs: &["self"],
    outputs: &["then", "ReturnValue"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: None,
};

/// Spawns an actor of the class on "Class" at the transform on "SpawnTransform", as
/// "CollisionHandlingOverride" says to where it would collide, owned by the actor on "Owner",
/// with its root's scale as "TransformScaleMethod" says, on "ReturnValue", and with a pin of its
/// own for each property its class exposes on spawn. It compiles to a call of
/// `BeginDeferredActorSpawnFromClass`, a set by name of each exposed property given, and a call
/// of `FinishSpawningActor`.
pub const SPAWN_ACTOR_NODE: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_SpawnActorFromClass",
    properties: &[],
    reshape: &["Class"],
    inputs: &["SpawnTransform", "CollisionHandlingOverride", "Owner", "TransformScaleMethod"],
    outputs: &["then", "ReturnValue"],
    missing: &[],
    made_inputs: Some("the properties its class exposes on spawn"),
    finish: None,
    handler: None,
};

/// Creates a drag and drop operation of the class on "Class", on "ReturnValue", with a pin for
/// each property the class exposes on spawn: the operation's own, which are its pins as the
/// palette offers it, and any a subclass adds. It compiles to a call of
/// `CreateDragDropOperation` and a set by name of each pin given.
pub const CREATE_DRAG_DROP_NODE: Node = Node {
    class: "/Script/UMGEditor.K2Node_CreateDragDropOperation",
    properties: &[],
    reshape: &["Class"],
    inputs: &["DefaultDragVisual", "Offset", "Payload", "Pivot", "Tag"],
    outputs: &["then", "ReturnValue"],
    missing: &[],
    made_inputs: Some("the properties its class exposes on spawn"),
    finish: None,
    handler: None,
};

/// Input Key: an event of an actor's that takes input, run when its key, held with its modifiers,
/// is pressed or released. The compiler makes an event of each exec output wired, and binds it to
/// the key in the class's `InputKeyDelegateBinding`.
pub const INPUT_KEY: Node = Node {
    class: "/Script/BlueprintGraph.K2Node_InputKey",
    properties: &["InputKey", "bControl", "bAlt", "bShift", "bCommand", "bConsumeInput", "bExecuteWhenPaused", "bOverrideParentBinding"],
    reshape: &[],
    inputs: &[],
    outputs: &["Pressed", "Released", "Key"],
    missing: &[],
    made_inputs: None,
    finish: None,
    handler: None,
};

/// A node that is an event of its own, as Input Key is, rather than an event a class declares. A
/// source handles one of its exec outputs with `on Name(property: value, ...).Output(params)`,
/// giving the node's properties by name, as its Details panel sets them, and naming the values
/// every exec output passes, or none of them.
pub struct EventNode {
    /// What a source calls it: the node's class without `K2Node_`.
    pub name: &'static str,
    pub node: &'static Node,
    /// Each property a source may give, with its type as a source names it: a plain type, or a
    /// struct by its full path.
    pub properties: &'static [(&'static str, &'static str)],
    /// The exec outputs a handler may run on.
    pub runs: &'static [&'static str],
    /// The values each exec output passes, by pin, with their types as `properties` names them.
    pub passes: &'static [(&'static str, &'static str)],
}

pub const EVENT_NODES: &[EventNode] = &[EventNode {
    name: "InputKey",
    node: &INPUT_KEY,
    properties: &[
        ("InputKey", "/Script/InputCore.Key"),
        ("bControl", "bool"),
        ("bAlt", "bool"),
        ("bShift", "bool"),
        ("bCommand", "bool"),
        ("bConsumeInput", "bool"),
        ("bExecuteWhenPaused", "bool"),
        ("bOverrideParentBinding", "bool"),
    ],
    runs: &["Pressed", "Released"],
    passes: &[("Key", "/Script/InputCore.Key")],
}];

/// The event node a source names, when it names one.
pub fn event_node(name: &str) -> Option<&'static EventNode> {
    EVENT_NODES.iter().find(|e| e.name == name)
}

pub const NODES: &[&Node] = &[
    &BRANCH, &SELF, &ARRAY_GET, &DATA_TABLE_ROW, &ENUM_LITERAL, &BYTE_TO_ENUM, &CAST, &CLASS_CAST, &ENGINE_SUBSYSTEM, &EDITOR_SUBSYSTEM,
    &FORMAT_TEXT, &CREATE_WIDGET_NODE, &CONSTRUCT_NODE, &ENTRY, &EVENT, &CUSTOM_EVENT, &CALL, &MESSAGE, &CALL_PARENT, &GET, &SET,
    &RESULT, &BREAK, &MAKE, &ENUM_EQUAL, &SET_FIELDS, &BOUND_EVENT, &DELEGATE, &ADD_DELEGATE, &REMOVE_DELEGATE, &CLEAR_DELEGATE,
    &BROADCAST, &ADD_COMPONENT, &SPAWN_ACTOR_NODE, &CREATE_DRAG_DROP_NODE, &INPUT_KEY,
];

/// Why Loom has no definition of a node the editor offers.
#[derive(Clone, Copy)]
pub enum Gap {
    /// Another definition's handler builds it too.
    BuiltBy(&'static Node),
    /// A source writes what it does another way, given here, from nodes Loom does build.
    Rewritten(&'static str),
    /// A source cannot say what it does yet, for the reason given.
    NotYet(&'static str),
    /// Not yet looked into.
    Unchecked,
    /// It compiles to nothing: a comment, a reroute.
    Cosmetic,
    /// Only the editor or the compiler makes it, for the reason given; a person cannot place it.
    Internal(&'static str),
    /// Only an editor Blueprint can use it, which no game runs.
    EditorOnly,
    /// The engine keeps it only to load old Blueprints.
    Deprecated,
}

/// A node the editor offers that Loom has no definition of, by its class.
pub struct Unbuilt {
    pub class: &'static str,
    pub gap: Gap,
}

/// Every node of a module the editor offers that has no definition or entry of its own.
pub struct ModuleGap {
    pub module: &'static str,
    pub gap: Gap,
}

/// A macro of the engine's macro libraries, by its graph's path. Loom builds no macro: each is a
/// gap, most of them written another way.
pub struct Macro {
    pub path: &'static str,
    pub gap: Gap,
}

const fn unbuilt(class: &'static str, gap: Gap) -> Unbuilt {
    Unbuilt { class, gap }
}

pub const MODULE_GAPS: &[ModuleGap] = &[
    ModuleGap { module: "AIGraph", gap: Gap::NotYet("AI tasks") },
    ModuleGap { module: "AnimGraph", gap: Gap::NotYet("animation Blueprints") },
    ModuleGap { module: "AppleImageUtilsBlueprintSupport", gap: Gap::NotYet("image conversion tasks") },
    ModuleGap { module: "ControlRigDeveloper", gap: Gap::NotYet("animation Blueprints") },
    ModuleGap { module: "GameplayCamerasUncookedOnly", gap: Gap::NotYet("camera rig parameters") },
    ModuleGap { module: "GameplayTagsEditor", gap: Gap::NotYet("gameplay tag switches and comparisons") },
    ModuleGap { module: "GameplayTasksEditor", gap: Gap::NotYet("gameplay tasks") },
    ModuleGap { module: "IKRigDeveloper", gap: Gap::NotYet("animation Blueprints") },
    ModuleGap { module: "InputBlueprintNodes", gap: Gap::NotYet("enhanced input events") },
    ModuleGap { module: "MovieSceneTools", gap: Gap::NotYet("sequence bindings") },
    ModuleGap { module: "OnlineBlueprintSupport", gap: Gap::NotYet("online tasks") },
    ModuleGap { module: "PropertyAccessNode", gap: Gap::NotYet("property access") },
    ModuleGap { module: "PythonScriptPlugin", gap: Gap::EditorOnly },
    ModuleGap { module: "RigLogicDeveloper", gap: Gap::NotYet("animation Blueprints") },
    ModuleGap { module: "RigVMDeveloper", gap: Gap::NotYet("rig graphs") },
    ModuleGap { module: "StateTreeEditorModule", gap: Gap::NotYet("state trees") },
    ModuleGap { module: "UMGEditor", gap: Gap::NotYet("widget animations and drag and drop") },
];

pub const UNBUILT: &[Unbuilt] = &[
    // Events and functions.
    unbuilt("/Script/BlueprintGraph.K2Node_ActorBoundEvent", Gap::NotYet("a level's actors' events")),
    unbuilt("/Script/BlueprintGraph.K2Node_GeneratedBoundEvent", Gap::Internal("made by the editor for a bound event")),
    unbuilt("/Script/BlueprintGraph.K2Node_CallArrayFunction", Gap::BuiltBy(&CALL)),
    unbuilt("/Script/BlueprintGraph.K2Node_CallDataTableFunction", Gap::Unchecked),
    unbuilt("/Script/BlueprintGraph.K2Node_CallMaterialParameterCollectionFunction", Gap::Unchecked),
    unbuilt("/Script/BlueprintGraph.K2Node_CallFunctionOnMember", Gap::Internal("a call on a member, made by the compiler")),
    unbuilt("/Script/BlueprintGraph.K2Node_CommutativeAssociativeBinaryOperator", Gap::Rewritten("an operator or a call of its function")),
    unbuilt("/Script/BlueprintGraph.K2Node_PromotableOperator", Gap::Rewritten("an operator or a call of its function")),
    unbuilt("/Script/BlueprintGraph.K2Node_MathExpression", Gap::Rewritten("the expression it holds")),
    unbuilt("/Script/BlueprintGraph.K2Node_AsyncAction", Gap::NotYet("async actions")),
    // Variables and structs.
    unbuilt("/Script/BlueprintGraph.K2Node_VariableSetRef", Gap::Unchecked),
    unbuilt("/Script/BlueprintGraph.K2Node_StructMemberGet", Gap::Internal("a base of the struct nodes")),
    unbuilt("/Script/BlueprintGraph.K2Node_StructMemberSet", Gap::Internal("a base of the struct nodes")),
    unbuilt("/Script/BlueprintGraph.K2Node_Copy", Gap::Unchecked),
    unbuilt("/Script/BlueprintGraph.K2Node_InstancedStruct", Gap::NotYet("instanced structs")),
    unbuilt("/Script/BlueprintGraph.K2Node_TemporaryVariable", Gap::Internal("a macro's local")),
    unbuilt("/Script/BlueprintGraph.K2Node_AssignmentStatement", Gap::Internal("a macro's assignment")),
    unbuilt("/Script/BlueprintGraph.K2Node_PureAssignmentStatement", Gap::Internal("made by the compiler")),
    unbuilt("/Script/BlueprintGraph.K2Node_SetVariableOnPersistentFrame", Gap::Internal("made by the compiler")),
    unbuilt("/Script/BlueprintGraph.K2Node_MakeVariable", Gap::Internal("made by the compiler")),
    unbuilt("/Script/BlueprintGraph.K2Node_LocalVariable", Gap::Deprecated),
    unbuilt("/Script/BlueprintGraph.K2Node_Literal", Gap::NotYet("a level's actors")),
    // Flow.
    unbuilt("/Script/BlueprintGraph.K2Node_ExecutionSequence", Gap::Rewritten("statements, one after another")),
    unbuilt("/Script/BlueprintGraph.K2Node_Select", Gap::Rewritten("an if or match expression")),
    unbuilt("/Script/BlueprintGraph.K2Node_SwitchInteger", Gap::Rewritten("match, as branches")),
    unbuilt("/Script/BlueprintGraph.K2Node_SwitchName", Gap::Rewritten("match, as branches")),
    unbuilt("/Script/BlueprintGraph.K2Node_SwitchString", Gap::Rewritten("match, as branches")),
    unbuilt("/Script/BlueprintGraph.K2Node_SwitchEnum", Gap::Rewritten("match, as branches")),
    unbuilt("/Script/BlueprintGraph.K2Node_MapForEach", Gap::Rewritten("for key, value in map")),
    unbuilt("/Script/BlueprintGraph.K2Node_SetForEach", Gap::Rewritten("for item in set")),
    unbuilt("/Script/BlueprintGraph.K2Node_ForEachElementInEnum", Gap::NotYet("walking an enum's values")),
    unbuilt("/Script/BlueprintGraph.K2Node_MultiGate", Gap::NotYet("a node that keeps state between runs")),
    unbuilt("/Script/BlueprintGraph.K2Node_DoOnceMultiInput", Gap::NotYet("a node that keeps state between runs")),
    unbuilt("/Script/BlueprintGraph.K2Node_Timeline", Gap::NotYet("timelines")),
    unbuilt("/Script/BlueprintGraph.K2Node_MacroInstance", Gap::Internal("each macro has an entry of its own in MACROS")),
    unbuilt("/Script/BlueprintGraph.K2Node_Composite", Gap::Rewritten("the statements of the collapsed graph")),
    unbuilt("/Script/BlueprintGraph.K2Node_Tunnel", Gap::Internal("a collapsed graph's or a macro's edge")),
    unbuilt("/Script/BlueprintGraph.K2Node_TunnelBoundary", Gap::Internal("made by the compiler")),
    // Enums.
    unbuilt("/Script/BlueprintGraph.K2Node_EnumInequality", Gap::Rewritten("!=, as Equal (Enum) and not")),
    unbuilt("/Script/BlueprintGraph.K2Node_GetEnumeratorName", Gap::Unchecked),
    unbuilt("/Script/BlueprintGraph.K2Node_GetEnumeratorNameAsString", Gap::Rewritten("string() of an enum, a call of the function it expands to")),
    unbuilt("/Script/BlueprintGraph.K2Node_GetNumEnumEntries", Gap::NotYet("an enum's count of values")),
    unbuilt("/Script/BlueprintGraph.K2Node_BitmaskLiteral", Gap::NotYet("bitmask literals")),
    // Containers.
    unbuilt("/Script/BlueprintGraph.K2Node_MakeArray", Gap::Rewritten("an array literal, as Add calls")),
    unbuilt("/Script/BlueprintGraph.K2Node_MakeMap", Gap::Rewritten("a map literal, as Add calls")),
    unbuilt("/Script/BlueprintGraph.K2Node_MakeSet", Gap::Unchecked),
    // Objects and classes.
    unbuilt("/Script/BlueprintGraph.K2Node_SpawnActor", Gap::Deprecated),
    unbuilt("/Script/BlueprintGraph.K2Node_AddComponentByClass", Gap::NotYet("adding a component of a class chosen as it runs")),
    unbuilt("/Script/BlueprintGraph.K2Node_GetClassDefaults", Gap::NotYet("reading a class's defaults")),
    unbuilt("/Script/BlueprintGraph.K2Node_GetSubsystem", Gap::NotYet("a game instance's subsystems")),
    unbuilt("/Script/BlueprintGraph.K2Node_GetSubsystemFromPC", Gap::NotYet("a player's subsystems")),
    unbuilt("/Script/BlueprintGraph.K2Node_ConvertAsset", Gap::Unchecked),
    unbuilt("/Script/BlueprintGraph.K2Node_LoadAsset", Gap::NotYet("loading an asset without waiting; load() waits")),
    unbuilt("/Script/BlueprintGraph.K2Node_LoadAssetClass", Gap::NotYet("loading a class without waiting; load() waits")),
    unbuilt("/Script/BlueprintGraph.K2Node_DeadClass", Gap::Internal("stands in for a class that no longer exists")),
    // Text and data.
    unbuilt("/Script/BlueprintGraph.K2Node_GenericToText", Gap::Unchecked),
    unbuilt("/Script/BlueprintGraph.K2Node_EaseFunction", Gap::NotYet("the Ease node")),
    // Delegates.
    unbuilt("/Script/BlueprintGraph.K2Node_AssignDelegate", Gap::Unchecked),
    unbuilt("/Script/BlueprintGraph.K2Node_DelegateSet", Gap::Deprecated),
    // Input.
    unbuilt("/Script/BlueprintGraph.K2Node_InputKeyEvent", Gap::Internal("made by the compiler for an input event")),
    unbuilt("/Script/BlueprintGraph.K2Node_InputAction", Gap::NotYet("input events")),
    unbuilt("/Script/BlueprintGraph.K2Node_InputActionEvent", Gap::Internal("made by the compiler for an input event")),
    unbuilt("/Script/BlueprintGraph.K2Node_InputAxisEvent", Gap::NotYet("input events")),
    unbuilt("/Script/BlueprintGraph.K2Node_InputAxisKeyEvent", Gap::NotYet("input events")),
    unbuilt("/Script/BlueprintGraph.K2Node_InputVectorAxisEvent", Gap::NotYet("input events")),
    unbuilt("/Script/BlueprintGraph.K2Node_InputTouch", Gap::NotYet("input events")),
    unbuilt("/Script/BlueprintGraph.K2Node_InputTouchEvent", Gap::Internal("made by the compiler for an input event")),
    unbuilt("/Script/BlueprintGraph.K2Node_GetInputAxisValue", Gap::NotYet("input axis values")),
    unbuilt("/Script/BlueprintGraph.K2Node_GetInputAxisKeyValue", Gap::NotYet("input axis values")),
    unbuilt("/Script/BlueprintGraph.K2Node_GetInputVectorAxisValue", Gap::NotYet("input axis values")),
    // The editor's own.
    unbuilt("/Script/BlueprintGraph.K2Node_GetEditorProperty", Gap::EditorOnly),
    unbuilt("/Script/BlueprintGraph.K2Node_SetEditorProperty", Gap::EditorOnly),
    unbuilt("/Script/BlueprintGraph.K2Node_Knot", Gap::Cosmetic),
    unbuilt("/Script/UnrealEd.EdGraphNode_Comment", Gap::Cosmetic),
    unbuilt("/Script/Engine.EdGraphNode_Documentation", Gap::Cosmetic),
];

#[cfg(test)]
const STANDARD_MACROS: &str = "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros";

pub const MACROS: &[Macro] = &[
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:ForEachLoop", gap: Gap::Rewritten("for item in array") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:ForEachLoopWithBreak", gap: Gap::Rewritten("for item in array, with break") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:ReverseForEachLoop", gap: Gap::NotYet("walking an array backwards") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:ForLoop", gap: Gap::Rewritten("for i in first..last") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:ForLoopWithBreak", gap: Gap::Rewritten("for i in first..last, with break") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:WhileLoop", gap: Gap::Rewritten("while") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:IncrementInt", gap: Gap::Rewritten("+= 1") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:IncrementFloat", gap: Gap::Rewritten("+= 1.0") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:DecrementInt", gap: Gap::Rewritten("-= 1") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:DecrementFloat", gap: Gap::Rewritten("-= 1.0") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:NegateInt", gap: Gap::Rewritten("-x") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:NegateFloat", gap: Gap::Rewritten("-x") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:CompareInt", gap: Gap::Rewritten("if, with < and ==") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:CompareFloat", gap: Gap::Rewritten("if, with < and ==") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:IsValid", gap: Gap::Unchecked },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:DoOnce", gap: Gap::NotYet("a node that keeps state between runs") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:Do N", gap: Gap::NotYet("a node that keeps state between runs") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:FlipFlop", gap: Gap::NotYet("a node that keeps state between runs") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:Gate", gap: Gap::NotYet("a node that keeps state between runs") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:Can Execute Cosmetic Events", gap: Gap::NotYet("networking") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:Create and Assign MID", gap: Gap::NotYet("dynamic material instances") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:CreateTransaction", gap: Gap::EditorOnly },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:ManipulateIntInternal", gap: Gap::Internal("used by the other macros") },
    Macro { path: "/Engine/EditorBlueprintResources/StandardMacros.StandardMacros:ManipulateFloatInternal", gap: Gap::Internal("used by the other macros") },
    Macro { path: "/Engine/EditorBlueprintResources/ActorMacros.ActorMacros:Switch Has Authority", gap: Gap::NotYet("networking") },
    Macro { path: "/Engine/EditorBlueprintResources/ActorMacros.ActorMacros:Create and Assign RenderTarget", gap: Gap::NotYet("render targets") },
    Macro { path: "/Engine/EditorBlueprintResources/ActorComponentMacros.ActorComponentMacros:Switch Has Authority", gap: Gap::NotYet("networking") },
    Macro { path: "/Engine/ArtTools/RenderToTexture/Macros/RenderToTextureMacros.RenderToTextureMacros:2D Grid Execution Macro", gap: Gap::EditorOnly },
    Macro { path: "/Engine/ArtTools/RenderToTexture/Macros/RenderToTextureMacros.RenderToTextureMacros:Array to HLSL Float Array", gap: Gap::EditorOnly },
    Macro { path: "/Engine/ArtTools/RenderToTexture/Macros/RenderToTextureMacros.RenderToTextureMacros:Array to HLSL Int Array", gap: Gap::EditorOnly },
];

/// What Loom does with a node the editor offers: the definition that builds it, else the gap
/// it is. None for a node nothing here decides.
pub fn decided(class: &str, module: &str) -> Option<Result<&'static Node, Gap>> {
    if let Some(node) = NODES.iter().copied().find(|n| n.class == class) {
        return Some(Ok(node));
    }
    UNBUILT.iter().find(|u| u.class == class).map(|u| Err(u.gap)).or_else(|| MODULE_GAPS.iter().find(|m| m.module == module).map(|m| Err(m.gap)))
}

pub const CREATE_WIDGET: Builtin = Builtin {
    name: "create_widget",
    node: &CREATE_WIDGET_NODE,
    args: &[
        Arg { pin: "Class", name: "class", kind: ArgKind::Class { base: USER_WIDGET, refused: &[] }, optional: false },
        Arg { pin: "OwningPlayer", name: "owning_player", kind: ArgKind::Object(PLAYER_CONTROLLER), optional: true },
    ],
    result: "ReturnValue",
    compiles_to: "/Script/UMG.WidgetBlueprintLibrary:Create",
};

pub const CREATE_DRAG_DROP: Builtin = Builtin {
    name: "create_drag_drop",
    node: &CREATE_DRAG_DROP_NODE,
    args: &[Arg { pin: "Class", name: "class", kind: ArgKind::Class { base: "/Script/UMG.DragDropOperation", refused: &[] }, optional: false }],
    result: "ReturnValue",
    compiles_to: "/Script/UMG.WidgetBlueprintLibrary:CreateDragDropOperation",
};

pub const CONSTRUCT: Builtin = Builtin {
    name: "construct",
    node: &CONSTRUCT_NODE,
    args: &[
        Arg {
            pin: "Class",
            name: "class",
            kind: ArgKind::Class {
                base: OBJECT,
                refused: &[
                    Refused { class: ACTOR, why: "an actor; spawn it with spawn()" },
                    Refused { class: USER_WIDGET, why: "a widget Blueprint; make it with create_widget()" },
                ],
            },
            optional: false,
        },
        Arg { pin: "self", name: "outer", kind: ArgKind::Object(OBJECT), optional: false },
    ],
    result: "ReturnValue",
    compiles_to: "/Script/Engine.GameplayStatics:SpawnObject",
};

/// Where Spawn Actor from Class's node compiles to, which `FinishSpawningActor` completes.
pub const SPAWN_BEGIN: &str = "/Script/Engine.GameplayStatics:BeginDeferredActorSpawnFromClass";
pub const SPAWN_FINISH: &str = "/Script/Engine.GameplayStatics:FinishSpawningActor";

pub const SPAWN: Builtin = Builtin {
    name: "spawn",
    node: &SPAWN_ACTOR_NODE,
    args: &[
        Arg { pin: "Class", name: "class", kind: ArgKind::Class { base: ACTOR, refused: &[] }, optional: false },
        Arg { pin: "SpawnTransform", name: "transform", kind: ArgKind::Value("struct:/Script/CoreUObject.Transform"), optional: false },
        Arg { pin: "CollisionHandlingOverride", name: "collision", kind: ArgKind::Value("enum:/Script/Engine.ESpawnActorCollisionHandlingMethod"), optional: true },
        Arg { pin: "Owner", name: "owner", kind: ArgKind::Object(ACTOR), optional: true },
        Arg { pin: "TransformScaleMethod", name: "scale_method", kind: ArgKind::Value("enum:/Script/Engine.ESpawnActorScaleMethod"), optional: true },
    ],
    result: "ReturnValue",
    compiles_to: SPAWN_BEGIN,
};

/// The engine's subsystem of a class, which sets the node's `CustomClass` rather than a pin.
pub const SUBSYSTEM: Builtin = Builtin {
    name: "subsystem",
    node: &ENGINE_SUBSYSTEM,
    args: &[Arg { pin: "CustomClass", name: "class", kind: ArgKind::Class { base: "/Script/Engine.EngineSubsystem", refused: &[] }, optional: false }],
    result: "ReturnValue",
    compiles_to: "/Script/Engine.SubsystemBlueprintLibrary:GetEngineSubsystem",
};

/// The editor's subsystem of a class: subsystem() in an editor Blueprint, by the class's base.
pub const EDITOR_SUBSYSTEM_OF: Builtin = Builtin {
    name: "subsystem",
    node: &EDITOR_SUBSYSTEM,
    args: &[Arg { pin: "CustomClass", name: "class", kind: ArgKind::Class { base: "/Script/EditorSubsystem.EditorSubsystem", refused: &[] }, optional: false }],
    result: "ReturnValue",
    compiles_to: "/Script/UnrealEd.EditorSubsystemBlueprintLibrary:GetEditorSubsystem",
};

pub const BUILTINS: &[&Builtin] = &[&CREATE_WIDGET, &CREATE_DRAG_DROP, &CONSTRUCT, &SPAWN, &SUBSYSTEM, &EDITOR_SUBSYSTEM_OF];

/// The built-ins by a name in a source: more than one when which node is made depends on the
/// base of the class it is given, as subsystem()'s does.
pub fn named(name: &str) -> Vec<&'static Builtin> {
    BUILTINS.iter().copied().filter(|b| b.name == name).collect()
}

/// The built-in whose node compiles to a call of `<owner>:<function>`.
pub fn compiled_from(owner: &str, function: &str) -> Option<&'static Builtin> {
    BUILTINS.iter().copied().find(|b| b.compiles_to.split_once(':') == Some((owner, function)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeSet;

    use crate::fixtures::inventory;

    #[test]
    fn each_node_gives_or_lists_every_pin_the_editor_gives_it() {
        let inventory = inventory();
        for node in NODES {
            let offered = &inventory["nodes"][node.class];
            assert!(offered.is_object(), "the editor has no node {}", node.class);
            let shapes = offered["inputs"].as_array().unwrap();
            // A node the palette offers only for a field, such as an enum's literal, has no shape
            // of its own to check against.
            if shapes.is_empty() {
                continue;
            }
            let offered: BTreeSet<&str> = shapes.iter()
                .flat_map(|shape| shape.as_array().unwrap())
                .map(|pin| pin.as_str().unwrap().split_once(": ").unwrap().0)
                .collect();
            let named: BTreeSet<&str> = node.inputs.iter().chain(node.reshape).copied().chain(node.missing.iter().map(|(pin, _)| *pin)).collect();
            let unhandled: Vec<_> = offered.difference(&named).collect();
            assert!(unhandled.is_empty(), "{}: pins neither given nor listed as missing: {unhandled:?}", node.class);
            let unknown: Vec<_> = named.difference(&offered).collect();
            assert!(unknown.is_empty(), "{}: pins the node does not have: {unknown:?}", node.class);
        }
    }

    #[test]
    fn each_node_the_editor_offers_is_built_or_a_gap() {
        let inventory = inventory();
        let nodes = inventory["nodes"].as_object().unwrap();
        let undecided: Vec<&String> = nodes.iter().filter(|(class, node)| decided(class, node["module"].as_str().unwrap()).is_none()).map(|(c, _)| c).collect();
        assert!(undecided.is_empty(), "nodes the editor offers that are neither built nor a gap: {undecided:#?}");
        let stale: Vec<&str> = UNBUILT.iter().map(|u| u.class).filter(|c| !nodes.contains_key(*c)).collect();
        assert!(stale.is_empty(), "gaps for nodes the editor does not offer: {stale:#?}");
        let both: Vec<&str> = UNBUILT.iter().map(|u| u.class).filter(|c| NODES.iter().any(|n| n.class == *c)).collect();
        assert!(both.is_empty(), "nodes both built and a gap: {both:#?}");
    }

    #[test]
    fn each_engine_macro_is_a_gap() {
        let inventory = inventory();
        let offered: BTreeSet<&str> = inventory["macros"].as_object().unwrap().keys().map(String::as_str).collect();
        let listed: BTreeSet<&str> = MACROS.iter().map(|m| m.path).collect();
        assert!(listed.iter().any(|p| p.starts_with(STANDARD_MACROS)));
        let undecided: Vec<_> = offered.difference(&listed).collect();
        assert!(undecided.is_empty(), "macros neither written another way nor a gap: {undecided:#?}");
        let stale: Vec<_> = listed.difference(&offered).collect();
        assert!(stale.is_empty(), "gaps for macros the editor does not offer: {stale:#?}");
    }

    #[test]
    fn each_event_nodes_properties_and_pins_are_its_nodes() {
        for event in EVENT_NODES {
            assert!(NODES.iter().any(|n| std::ptr::eq(*n, event.node)), "{}'s node is not in NODES", event.name);
            assert_eq!(event.node.class.rsplit_once(".K2Node_").map(|(_, n)| n), Some(event.name), "an event node is named for its class");
            for (property, _) in event.properties {
                assert!(event.node.properties.contains(property), "{}: no property {property}", event.name);
            }
            for pin in event.runs.iter().chain(event.passes.iter().map(|(p, _)| p)) {
                event.node.pin(pin);
            }
        }
    }

    #[test]
    fn each_handler_a_node_names_is_one_the_plugin_has() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugin/Loom/Source/LoomEditor/Private/LoomApplier.cpp");
        let source = std::fs::read_to_string(path).unwrap();
        let start = source.find("bool FLoomApplier::OpNode(").expect("LoomApplier.cpp has OpNode");
        let end = start + 1 + source[start + 1..].find("\nbool FLoomApplier::").unwrap();
        let has: BTreeSet<&str> = source[start..end].split("Kind == TEXT(\"").skip(1).map(|rest| rest.split('"').next().unwrap()).collect();
        let named: BTreeSet<&str> = NODES.iter().filter_map(|n| n.handler).chain(["generic"]).collect();
        assert_eq!(named, has, "the handlers the definitions name, and the kinds the plugin builds");
    }

    #[test]
    fn each_finish_a_node_names_is_one_the_plugin_has() {
        let path = concat!(env!("CARGO_MANIFEST_DIR"), "/../../plugin/Loom/Source/LoomEditor/Private/LoomApplier.cpp");
        let source = std::fs::read_to_string(path).unwrap();
        let start = source.find("FinishTable = {").expect("LoomApplier.cpp has a FinishTable");
        let end = start + source[start..].find("};").unwrap();
        let has: BTreeSet<&str> = source[start..end].split("{TEXT(\"").skip(1).map(|rest| rest.split('"').next().unwrap()).collect();
        let named: BTreeSet<&str> = NODES.iter().filter_map(|n| n.finish).collect();
        assert_eq!(named, has, "the finishes the definitions name, and those the plugin has");
    }

    #[test]
    fn each_builtin_gives_its_arguments_to_pins_or_properties_its_node_declares() {
        for builtin in BUILTINS {
            assert!(NODES.iter().any(|n| std::ptr::eq(*n, builtin.node)), "{}'s node is not in NODES", builtin.name);
            for arg in builtin.args {
                let sets = builtin.node.properties.contains(&arg.pin);
                if !sets {
                    builtin.node.pin(arg.pin);
                }
                let reshapes = builtin.node.reshape.contains(&arg.pin);
                assert_eq!(matches!(arg.kind, ArgKind::Class { .. }), reshapes || sets, "{}: {} reshapes its node or sets its property only if it is a class", builtin.name, arg.name);
            }
            builtin.node.pin(builtin.result);
        }
    }

    #[test]
    fn builtins_by_one_name_differ_only_in_their_class_arguments_base() {
        for builtin in BUILTINS {
            for other in named(builtin.name) {
                assert_eq!(builtin.args.len(), other.args.len(), "{}", builtin.name);
                for (a, b) in builtin.args.iter().zip(other.args) {
                    assert_eq!((a.pin, a.name, a.optional), (b.pin, b.name, b.optional), "{}", builtin.name);
                    assert_eq!(matches!(a.kind, ArgKind::Class { .. }), matches!(b.kind, ArgKind::Class { .. }), "{}", builtin.name);
                }
            }
        }
    }
}
