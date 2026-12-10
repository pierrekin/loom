//! The lifter end to end: inputs written by hand, as a producer of `loom.cooked` writes them,
//! lifted against the test types, and the printed source checked, then compiled as any other.

use loom_cooked::{Asset, Values};
use serde_json::{json, Value};

use super::{lift, Lifted};
use crate::built::{self, Local};
use crate::lower::tests::{compile_together, db};

/// The folder the test assets live in.
const FOLDER: &str = "/Game/Shop";

/// The class of a test Blueprint, by the Blueprint's name: `/Game/Shop/BP_Shop.BP_Shop_C`.
fn class(bp: &str) -> String {
    format!("{FOLDER}/{bp}.{bp}_C")
}

/// A type with nothing more to it than its kind, as `int`.
fn t(kind: &str) -> Value {
    json!({"kind": kind})
}

fn object_ty(class: &str) -> Value {
    json!({"kind": "object", "class": class})
}

fn struct_ty(structure: &str) -> Value {
    json!({"kind": "struct", "structure": structure})
}

fn enum_ty(enumeration: &str) -> Value {
    json!({"kind": "enum", "enumeration": enumeration})
}

/// A byte that holds an enum's value, as a Blueprint's variable of a user enum is.
fn byte_enum_ty(enumeration: &str) -> Value {
    json!({"kind": "byte", "enumeration": enumeration})
}

fn array_ty(item: Value) -> Value {
    json!({"kind": "array", "item": item})
}

/// A variable, a field or a local.
fn prop(name: &str, ty: Value) -> Value {
    json!({"name": name, "type": ty})
}

/// A function's parameter, passed as `how` says: `in`, `ref`, `out` or `return`.
fn param(name: &str, ty: Value, how: &str) -> Value {
    json!({"name": name, "type": ty, "param": how})
}

/// A variable a node that makes an object of its class has a pin for.
fn exposed(mut p: Value) -> Value {
    p["expose_on_spawn"] = json!(true);
    p
}

/// A variable each instance can set.
fn editable(mut p: Value) -> Value {
    p["editable"] = json!(true);
    p
}

fn int_prop(name: &str) -> Value {
    prop(name, t("int"))
}

fn int_param(name: &str, how: &str) -> Value {
    param(name, t("int"), how)
}

fn variable(owner: &str, p: &Value) -> Value {
    json!({"owner": owner, "name": p["name"], "property": p})
}

/// One of the function's locals or parameters. The owner, the function, is BP_Shop's, which the
/// lifter does not read.
fn local(p: Value) -> Value {
    json!({"token": "Local", "variable": variable(&format!("{}:Function", class("BP_Shop")), &p)})
}

fn out_local(p: Value) -> Value {
    json!({"token": "LocalOut", "variable": variable(&format!("{}:Function", class("BP_Shop")), &p)})
}

/// One of the Blueprint's own variables.
fn member(bp: &str, p: Value) -> Value {
    json!({"token": "Instance", "variable": variable(&class(bp), &p)})
}

fn int(n: i64) -> Value {
    json!({"token": "Int", "value": n})
}

fn byte(n: u8) -> Value {
    json!({"token": "Byte", "value": n})
}

fn boolean(b: bool) -> Value {
    json!({"token": "Bool", "value": b})
}

fn string(s: &str) -> Value {
    json!({"token": "String", "value": s})
}

fn self_() -> Value {
    json!({"token": "Self"})
}

/// A call of the function at a path, `/Script/Engine.KismetMathLibrary:Sin`.
fn call(function: &str, args: Vec<Value>) -> Value {
    json!({"token": "Call", "function": function, "args": args})
}

fn math(function: &str, args: Vec<Value>) -> Value {
    call(&format!("/Script/Engine.KismetMathLibrary:{function}"), args)
}

/// An expression as a statement, at its offset.
fn at(offset: usize, mut expr: Value) -> Value {
    expr["at"] = json!(offset);
    expr
}

fn let_(offset: usize, target: Value, value: Value) -> Value {
    json!({"at": offset, "token": "Let", "variable": target, "value": value})
}

fn jump_if_not(offset: usize, cond: Value, to: usize) -> Value {
    json!({"at": offset, "token": "JumpIfNot", "condition": cond, "to": to})
}

fn jump(offset: usize, to: usize) -> Value {
    json!({"at": offset, "token": "Jump", "to": to})
}

/// The event graph's jump to the entry point it was called with.
fn computed_jump(offset: usize, entry: &Value) -> Value {
    json!({"at": offset, "token": "ComputedJump", "offset": local(entry.clone())})
}

/// An event's stub: a call of BP_Shop's event graph at the event's entry point.
fn call_graph(entry: i64) -> Value {
    at(0, call(&format!("{}:ExecuteUbergraph_BP_Shop", class("BP_Shop")), vec![int(entry)]))
}

/// A call of a function on the object it is made through, by name.
fn virtual_call(offset: usize, function: &str) -> Value {
    json!({"at": offset, "token": "VirtualCall", "function": function, "args": []})
}

/// A function's end: its return, then the end of its script.
fn ends(offset: usize) -> Vec<Value> {
    vec![json!({"at": offset, "token": "Return"}), json!({"at": offset + 2, "token": "EndOfScript"})]
}

fn function(name: &str, locals: Vec<Value>, mut code: Vec<Value>, ends_at: usize) -> Value {
    code.extend(ends(ends_at));
    json!({"name": name, "properties": locals, "bytecode": code})
}

/// An event, or an event's stub.
fn event(mut f: Value) -> Value {
    f["event"] = json!(true);
    f
}

/// An event that overrides the parent's, as the construction script does, whose own code is its
/// handler rather than a stub.
fn overriding(mut f: Value) -> Value {
    f["overrides"] = json!(true);
    f
}

/// An engine event a Blueprint handles, as ReceiveBeginPlay.
fn protected_event(mut f: Value) -> Value {
    f["access"] = json!("protected");
    event(f)
}

fn values(v: Value) -> Values {
    serde_json::from_value(v).unwrap()
}

/// A Blueprint: an actor's class with its variables, their defaults, and its functions.
fn blueprint(name: &str, vars: Vec<Value>, defaults: Value, functions: Vec<Value>) -> Asset {
    Asset::Blueprint(Box::new(loom_cooked::Blueprint {
        path: format!("{FOLDER}/{name}"),
        class: format!("{name}_C"),
        widget: false,
        parent: "/Script/Engine.Actor".into(),
        interfaces: Vec::new(),
        properties: vars.into_iter().map(|p| serde_json::from_value(p).unwrap()).collect(),
        defaults: values(defaults),
        components: Vec::new(),
        component_templates: Vec::new(),
        functions: functions.into_iter().map(|f| serde_json::from_value(f).unwrap()).collect(),
        widget_tree: None,
        dynamic_bindings: Vec::new(),
        widget_bindings: Vec::new(),
        animations: Vec::new(),
        settings: Values::new(),
        inherited_components: Vec::new(),
    }))
}

/// The Blueprint an asset is, to change it.
fn class_of(asset: &mut Asset) -> &mut loom_cooked::Blueprint {
    match asset {
        Asset::Blueprint(bp) => bp,
        _ => panic!("{} is not a Blueprint", asset.path()),
    }
}

/// The source an asset lifted to, or a panic saying why it did not.
#[track_caller]
fn source_of<'l>(lifted: &'l [Lifted], path: &str) -> &'l str {
    let asset = lifted.iter().find(|l| l.path == path).unwrap_or_else(|| panic!("{path} was not lifted"));
    match &asset.source {
        Ok(text) => text,
        Err(e) => panic!("{path} failed: {e:#}"),
    }
}

/// Lifted sources must compile together against the same types they were lifted against.
#[track_caller]
fn compiles(sources: &[&str]) {
    compile_together(sources).unwrap_or_else(|e| panic!("{e}\n{}", sources.join("\n")));
}

#[test]
fn every_helper_writes_the_input_as_loom_cooked_reads_it() {
    // The helpers' JSON must be the format's own, so it reads back as the input a producer writes.
    let input = loom_cooked::Input::new(vec![blueprint("BP_Shop", vec![int_prop("Stock")], json!({"Stock": 5}), vec![function("Go", vec![], vec![], 0)])]);
    let text = serde_json::to_string(&input).unwrap();
    let read = loom_cooked::Input::parse(&text).unwrap();
    assert_eq!(serde_json::to_string(&read).unwrap(), text);
}

#[test]
fn a_handlers_local_of_a_struct_with_a_field_loom_cannot_write_is_lifted() {
    // Swept holds a weak reference, which loom has no type for. Deciding how to declare the event
    // graph's local of it reads only its fields' names.
    let kept = prop("Kept", struct_ty("/Script/Test.Swept"));
    let entry = int_param("EntryPoint", "in");
    let copy = prop("CallFunc_Copy_ReturnValue", struct_ty("/Script/Test.Swept"));
    let graph_code = vec![
        computed_jump(0, &entry),
        let_(10, local(copy.clone()), member("BP_Shop", kept.clone())),
        let_(30, member("BP_Shop", kept.clone()), local(copy.clone())),
    ];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry, copy], graph_code, 50);
    let begin_play = protected_event(function("ReceiveBeginPlay", vec![], vec![call_graph(10)], 15));
    let bp = blueprint("BP_Shop", vec![kept], json!({}), vec![graph, begin_play]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("on ReceiveBeginPlay {"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_struct_fields_name_is_matched_without_case_and_written_as_the_types_spell_it() {
    // A field's name is an FName: a cook may spell it as the game first did.
    let at = prop("At", struct_ty("/Script/CoreUObject.Vector"));
    let bp = blueprint("BP_Shop", vec![at], json!({"At": {"x": 1.5}}), vec![]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("var At: Vector = Vector(X: 1.5)\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_variable_with_a_default_and_a_function_that_branches_on_its_way_to_a_value() {
    // Price(Amount) returns twice the amount over ten, else the amount.
    let amount = int_param("Amount", "in");
    let ret = int_param("ReturnValue", "return");
    let over = prop("CallFunc_Greater_IntInt_ReturnValue", t("bool"));
    let doubled = int_prop("CallFunc_Multiply_IntInt_ReturnValue");
    let code = vec![
        let_(0, local(over.clone()), math("Greater_IntInt", vec![local(amount.clone()), int(10)])),
        jump_if_not(10, local(over.clone()), 40),
        let_(20, local(doubled.clone()), math("Multiply_IntInt", vec![local(amount.clone()), int(2)])),
        let_(25, out_local(ret.clone()), local(doubled.clone())),
        jump(30, 50),
        let_(40, out_local(ret.clone()), local(amount.clone())),
    ];
    let price = function("Price", vec![amount, ret, over, doubled], code, 50);
    let stock = editable(int_prop("Stock"));
    let bp = blueprint("BP_Shop", vec![stock], json!({"Stock": 5}), vec![price]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         editable var Stock: int = 5\n\n\
         fn Price(Amount: int) -> int {\n    \
             let result: int\n    \
             if Amount > 10 {\n        \
                 result = Amount * 2\n    \
             } else {\n        \
                 result = Amount\n    \
             }\n    \
             return result\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn an_if_expression_loom_built_is_read_back_as_one() {
    // Price(Amount) returns `if Amount > 10 { Amount * 2 } else { Amount }`: the build sets a local
    // of its own on each side, and returns it.
    let amount = int_param("Amount", "in");
    let ret = int_param("ReturnValue", "return");
    let over = prop("CallFunc_Greater_IntInt_ReturnValue", t("bool"));
    let doubled = int_prop("CallFunc_Multiply_IntInt_ReturnValue");
    let chosen = int_prop(&Local::If.name(1));
    let code = vec![
        let_(0, local(over.clone()), math("Greater_IntInt", vec![local(amount.clone()), int(10)])),
        jump_if_not(10, local(over.clone()), 40),
        let_(20, local(doubled.clone()), math("Multiply_IntInt", vec![local(amount.clone()), int(2)])),
        let_(25, local(chosen.clone()), local(doubled.clone())),
        jump(30, 45),
        let_(40, local(chosen.clone()), local(amount.clone())),
        let_(45, out_local(ret.clone()), local(chosen.clone())),
    ];
    let price = function("Price", vec![amount, ret, over, doubled, chosen], code, 50);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![price]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("let result = if Amount > 10 { Amount * 2 } else { Amount }\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn out_parameters_keep_their_assignments() {
    // Split(Total, out Half, out Rest): each output is set once, and the second reads the first.
    let total = int_param("Total", "in");
    let half = int_param("Half", "out");
    let rest = int_param("Rest", "out");
    let quotient = int_prop("CallFunc_Divide_IntInt_ReturnValue");
    let difference = int_prop("CallFunc_Subtract_IntInt_ReturnValue");
    let code = vec![
        let_(0, local(quotient.clone()), math("Divide_IntInt", vec![local(total.clone()), int(2)])),
        let_(10, out_local(half.clone()), local(quotient.clone())),
        let_(20, local(difference.clone()), math("Subtract_IntInt", vec![local(total.clone()), out_local(half.clone())])),
        let_(30, out_local(rest.clone()), local(difference.clone())),
    ];
    let split = function("Split", vec![total, half, rest, quotient, difference], code, 40);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![split]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         fn Split(Total: int, out Half: int, out Rest: int) {\n    \
             Half = Total / 2\n    \
             Rest = Total - Half\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn an_event_handler_in_the_event_graph_inlines_a_native_calls_temporary() {
    // ReceiveBeginPlay jumps into the event graph, which passes Rate through Sin and then
    // destroys the actor. The compiler's local for Sin's value is read where it is used.
    let rate = prop("Rate", t("double"));
    let entry = int_param("EntryPoint", "in");
    let sine = prop("CallFunc_Sin_ReturnValue", t("double"));
    let graph_code = vec![
        computed_jump(0, &entry),
        let_(10, local(sine.clone()), math("Sin", vec![member("BP_Shop", rate.clone())])),
        let_(30, member("BP_Shop", rate.clone()), local(sine.clone())),
        virtual_call(50, "K2_DestroyActor"),
    ];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry, sine], graph_code, 60);
    // The event's stub only calls the graph at the event's entry point.
    let begin_play = protected_event(function("ReceiveBeginPlay", vec![], vec![call_graph(10)], 15));
    let bp = blueprint("BP_Shop", vec![rate], json!({"Rate": 0.5}), vec![graph, begin_play]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Rate: float = 0.5\n\n\
         on ReceiveBeginPlay {\n    \
             Rate = KismetMathLibrary.Sin(Rate)\n    \
             K2_DestroyActor()\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn the_tracepoints_an_editor_compile_leaves_are_nothing() {
    // The editor's compile puts a tracepoint before the event graph's entry jump and between its
    // statements, each of which does nothing.
    let rate = prop("Rate", t("double"));
    let entry = int_param("EntryPoint", "in");
    let nothing = |offset: usize| json!({"at": offset, "token": "Nothing"});
    let graph_code = vec![
        nothing(0),
        computed_jump(1, &entry),
        nothing(10),
        let_(11, member("BP_Shop", rate.clone()), math("Sin", vec![member("BP_Shop", rate.clone())])),
        nothing(30),
        virtual_call(31, "K2_DestroyActor"),
    ];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry], graph_code, 60);
    let begin_play = protected_event(function("ReceiveBeginPlay", vec![], vec![call_graph(10)], 15));
    let bp = blueprint("BP_Shop", vec![rate], json!({}), vec![graph, begin_play]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("on ReceiveBeginPlay {\n    Rate = KismetMathLibrary.Sin(Rate)\n    K2_DestroyActor()\n}\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_call_that_leaves_out_its_last_inputs_gives_their_zeros_and_says_so() {
    // The engine runs a cooked call with fewer arguments than its function takes, giving the
    // rest their zeros, as a mod built against an older version of the function does.
    let log = at(0, call("/Script/Test.Judges:Log", vec![string("loaded")]));
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![function("Open", vec![], vec![log], 20)]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         fn Open() {\n    \
             // the cooked call of Judges.Log left out bPrependDate, which the engine gives its zero, so the zero is written here\n    \
             Judges.Log(\"loaded\", false)\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn a_delegate_bound_to_a_function_and_passed_to_a_call_is_the_function() {
    // Create Event wired to a call's delegate pin compiles to a local delegate bound to the
    // function, which the call is passed.
    let value = param("Value", t("double"), "in");
    let got = function("Got", vec![value], vec![], 10);
    let delegate = prop("K2Node_CreateDelegate_OutputDelegate", json!({"kind": "delegate", "signature": "/Script/Test.Judges:OnSingle__DelegateSignature"}));
    let bind = json!({"at": 0, "token": "BindDelegate", "function": "Got", "delegate": local(delegate.clone()), "object": self_()});
    let watch = at(20, call("/Script/Test.Judges:Watch", vec![local(delegate.clone())]));
    let start = function("Start", vec![delegate], vec![bind, watch], 40);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![got, start]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    Judges.Watch(Got)\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_broadcast_of_a_dispatcher_is_its_broadcast() {
    // Call on a dispatcher compiles to EX_CallMulticastDelegate with the dispatcher's signature
    // and the arguments in its parameters' order.
    let signature = format!("{}:Scored__DelegateSignature", class("BP_Shop"));
    let scored = prop("Scored", json!({"kind": "dispatcher", "signature": signature}));
    let points = int_param("Points", "in");
    let sig = function("Scored__DelegateSignature", vec![points], vec![], 0);
    let broadcast = json!({"at": 0, "token": "CallMulticastDelegate", "signature": signature, "dispatcher": member("BP_Shop", scored.clone()), "args": [int(100)]});
    let win = function("Win", vec![], vec![broadcast], 20);
    let bp = blueprint("BP_Shop", vec![scored], json!({}), vec![sig, win]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("dispatcher Scored(Points: int)\n"), "{source}");
    assert!(source.contains("    Scored.broadcast(100)\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_field_set_in_a_calls_output_sets_a_copy_of_it() {
    // Set Members wired to a call's output sets the field in the output's temporary, which is
    // then a variable of its own rather than the call's output read again.
    let spot = param("Spot", struct_ty("/Script/CoreUObject.Vector"), "out");
    let count = int_param("Count", "out");
    let pair = function("Pair", vec![spot, count], vec![], 0);
    let got_spot = prop("CallFunc_Pair_Spot", struct_ty("/Script/CoreUObject.Vector"));
    let got_count = int_prop("CallFunc_Pair_Count");
    let place = prop("Place", struct_ty("/Script/CoreUObject.Vector"));
    let stock = int_prop("Stock");
    let x = json!({"token": "StructMember", "variable": variable("/Script/CoreUObject.Vector", &prop("X", t("double"))), "value": local(got_spot.clone())});
    let code = vec![
        at(0, call(&format!("{}:Pair", class("BP_Shop")), vec![local(got_spot.clone()), local(got_count.clone())])),
        let_(20, x, json!({"token": "Float", "value": 1.5})),
        let_(40, member("BP_Shop", place.clone()), local(got_spot.clone())),
        let_(60, member("BP_Shop", stock.clone()), local(got_count.clone())),
    ];
    let go = function("Go", vec![got_spot, got_count], code, 80);
    let bp = blueprint("BP_Shop", vec![place, stock], json!({}), vec![pair, go]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    let pair2 = Pair()\n    let pairSpot: Vector = pair2.Spot\n    pairSpot.X = 1.5\n    Place = pairSpot\n    Stock = pair2.Count\n"), "{source}");
    compiles(&[source]);
}

/// A call of KismetSystemLibrary's Set<Type>PropertyByName, made through its default object.
fn set_by_name(offset: usize, function: &str, object: Value, property: &str, value: Value) -> Value {
    json!({
        "at": offset,
        "token": "Context",
        "fail_silent": false,
        "object": {"token": "Object", "path": "/Script/Engine.Default__KismetSystemLibrary"},
        "member": call(&format!("/Script/Engine.KismetSystemLibrary:{function}"), vec![object, json!({"token": "Name", "value": property}), value]),
    })
}

#[test]
fn a_property_set_by_name_that_its_class_lets_code_set_is_set() {
    // SetDoublePropertyByName on an object whose class has the property sets it, as a Set node
    // does.
    let rate = prop("Rate", t("double"));
    let other = param("Other", object_ty(&class("BP_Shop")), "in");
    let code = vec![set_by_name(0, "SetDoublePropertyByName", local(other.clone()), "Rate", json!({"token": "Float", "value": 2.5}))];
    let go = function("Go", vec![other], code, 40);
    let bp = blueprint("BP_Shop", vec![rate], json!({}), vec![go]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    Other.Rate = 2.5\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_components_value_is_named_as_its_class_spells_the_property() {
    // A name is an FName, which the engine compares without case, so a cook may spell a
    // property as the game first did.
    let mut bp = blueprint("BP_Shop", vec![], json!({}), vec![]);
    let values = values(json!({"relativeLocation": {"X": 1.0, "Y": 2.0, "Z": 3.0}}));
    class_of(&mut bp).components = vec![loom_cooked::Component { subobjects: Default::default(), parent: None, name: "Spot".into(), class: "/Script/Engine.SceneComponent".into(), values }];

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("RelativeLocation: Vector("), "{source}");
    compiles(&[source]);
}

#[test]
fn what_a_components_default_subobject_sets_is_a_field_through_the_field_that_holds_it() {
    // The field holds the subobject its class's constructor makes, which a rebuild makes again,
    // so its value, the subobject's path, is left out, and the subobject's own values are set
    // where it lies.
    let mut bp = blueprint("BP_Shop", vec![], json!({}), vec![]);
    let mesh = |held: &str, sets: Value| loom_cooked::Component {
        subobjects: [("MeshObject".to_string(), values(sets))].into(),
        parent: None,
        name: "Mesh".into(),
        class: "/Script/GeometryFramework.DynamicMeshComponent".into(),
        values: values(json!({ "MeshObject": held })),
    };
    let own = format!("{FOLDER}/BP_Shop.BP_Shop_C:Mesh_GEN_VARIABLE.DynamicMesh");
    class_of(&mut bp).components = vec![mesh(&own, json!({"bEnableMeshGenerator": true}))];
    let lifted = lift(&db(), vec![bp.clone()]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("component Mesh: DynamicMeshComponent(MeshObject.bEnableMeshGenerator: true)\n"), "{source}");
    compiles(&[source]);

    // One that sets nothing leaves the component with no fields.
    class_of(&mut bp).components = vec![mesh(&own, json!({}))];
    let lifted = lift(&db(), vec![bp.clone()]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("component Mesh: DynamicMeshComponent\n"), "{source}");

    // An object of the component's own that is no default subobject is one it made itself, whose
    // values the input does not give — directly or inside an array field like AssetUserData.
    let mut made = mesh(&own, json!({}));
    made.values.insert("MeshBodySetup".into(), json!(format!("{FOLDER}/BP_Shop.BP_Shop_C:Mesh_GEN_VARIABLE.BodySetup_0")));
    class_of(&mut bp).components = vec![made];
    let lifted = lift(&db(), vec![bp.clone()]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains("MeshBodySetup, which holds /Game/Shop/BP_Shop.BP_Shop_C:Mesh_GEN_VARIABLE.BodySetup_0, an object the component made itself"), "{err}");

    let mut nested = mesh(&own, json!({}));
    nested.values.insert("AssetUserData".into(), json!([format!("{FOLDER}/BP_Shop.BP_Shop_C:Mesh_GEN_VARIABLE.UserData_0")]));
    class_of(&mut bp).components = vec![nested];
    let lifted = lift(&db(), vec![bp.clone()]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains("AssetUserData, which holds /Game/Shop/BP_Shop.BP_Shop_C:Mesh_GEN_VARIABLE.UserData_0, an object the component made itself"), "{err}");

    // A field that holds a default subobject and points at another object is unexpected.
    class_of(&mut bp).components = vec![mesh("/Game/Shop/BP_Other.BP_Other_C:Mesh_GEN_VARIABLE.DynamicMesh", json!({}))];
    let lifted = lift(&db(), vec![bp]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains("not one of the component's own"), "{err}");
}

#[test]
fn what_an_inherited_components_default_subobject_sets_is_a_default_through_both() {
    let mut bp = blueprint("BP_Shop", vec![], json!({}), vec![]);
    class_of(&mut bp).parent = "/Game/Lib/BP_Meshed.BP_Meshed_C".into();
    class_of(&mut bp).inherited_components = vec![loom_cooked::Component {
        subobjects: [("MeshObject".to_string(), values(json!({"bEnableMeshGenerator": true})))].into(),
        parent: None,
        name: "M".into(),
        class: "/Script/GeometryFramework.DynamicMeshComponent".into(),
        values: values(json!({ "MeshObject": format!("{FOLDER}/BP_Shop.Default__BP_Shop_C:M.DynamicMesh") })),
    }];
    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("default M.MeshObject.bEnableMeshGenerator = true\n"), "{source}");
    assert!(!source.contains("default M.MeshObject ="), "{source}");
    compiles(&[source]);
}

#[test]
fn what_a_blueprint_sets_on_a_component_it_inherits_is_a_default_through_it() {
    let spot = prop("Spot", object_ty("/Script/Engine.SceneComponent"));
    let mut base = blueprint("BP_Base", vec![spot], json!({}), vec![]);
    class_of(&mut base).components = vec![loom_cooked::Component { subobjects: Default::default(), parent: None, name: "Spot".into(), class: "/Script/Engine.SceneComponent".into(), values: Values::new() }];
    let mut child = blueprint("BP_Child", vec![], json!({}), vec![]);
    class_of(&mut child).parent = format!("{FOLDER}/BP_Base.BP_Base_C");
    let values = values(json!({"relativeLocation": {"X": 1.0, "Y": 2.0, "Z": 3.0}}));
    class_of(&mut child).inherited_components = vec![loom_cooked::Component { subobjects: Default::default(), parent: None, name: "Spot".into(), class: "/Script/Engine.SceneComponent".into(), values }];
    let lifted = lift(&db(), vec![base, child]).unwrap();
    let (base, child) = (source_of(&lifted, "/Game/Shop/BP_Base"), source_of(&lifted, "/Game/Shop/BP_Child"));
    assert!(child.contains("default Spot.RelativeLocation.Z = 3.0\n"), "{child}");
    compiles(&[base, child]);
}

#[test]
fn a_default_of_a_variable_a_blueprint_parent_declares_is_a_default_of_the_child() {
    let base = blueprint("BP_Base", vec![int_prop("Count")], json!({}), vec![]);
    let mut child = blueprint("BP_Child", vec![], json!({"Count": 4}), vec![]);
    class_of(&mut child).parent = format!("{FOLDER}/BP_Base.BP_Base_C");
    let lifted = lift(&db(), vec![base, child]).unwrap();
    let (base, child) = (source_of(&lifted, "/Game/Shop/BP_Base"), source_of(&lifted, "/Game/Shop/BP_Child"));
    assert!(child.contains("default Count = 4\n"), "{child}");
    compiles(&[base, child]);
}

#[test]
fn a_property_set_by_name_that_a_set_cant_say_stays_the_call() {
    // The types give Actor no Owner code can set, so a set can't say it, and the source
    // calls the function by name, as the original did.
    let code = vec![set_by_name(0, "SetObjectPropertyByName", self_(), "Owner", self_())];
    let go = function("Go", vec![], code, 40);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![go]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("KismetSystemLibrary.SetObjectPropertyByName(self, \"Owner\", self)"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_struct_constant_with_no_values_is_the_struct_with_no_fields_given() {
    // A constant leaves out every field that is transient or only in the editor, which is all of
    // AssetData's, so loom's build writes AssetData() as a constant with no values.
    let found = param("Found", struct_ty("/Script/CoreUObject.AssetData"), "out");
    let code = vec![let_(0, out_local(found.clone()), json!({"token": "StructConst", "structure": "/Script/CoreUObject.AssetData", "fields": []}))];
    let go = function("Go", vec![found], code, 40);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![go]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    Found = AssetData()\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_handler_loom_built_into_a_function_of_its_own_is_that_function() {
    // Loom's build compiles `on ReceiveBeginPlay` into Loom_On_ReceiveBeginPlay, which the event
    // graph calls from the event, so the lift is the handler again.
    let rate = prop("Rate", t("double"));
    let entry = int_param("EntryPoint", "in");
    let handler_call = at(10, call(&format!("{}:{}", class("BP_Shop"), built::event_function("ReceiveBeginPlay")), vec![]));
    let graph_code = vec![computed_jump(0, &entry), handler_call];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry], graph_code, 30);
    let begin_play = protected_event(function("ReceiveBeginPlay", vec![], vec![call_graph(10)], 15));
    let sine = prop("CallFunc_Sin_ReturnValue", t("double"));
    let handler_code = vec![
        let_(0, local(sine.clone()), math("Sin", vec![member("BP_Shop", rate.clone())])),
        let_(20, member("BP_Shop", rate.clone()), local(sine.clone())),
    ];
    let handler = function(&built::event_function("ReceiveBeginPlay"), vec![sine], handler_code, 40);
    let bp = blueprint("BP_Shop", vec![rate], json!({}), vec![graph, begin_play, handler]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Rate: float\n\n\
         on ReceiveBeginPlay {\n    \
             Rate = KismetMathLibrary.Sin(Rate)\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn the_local_loom_holds_an_out_parameter_in_is_the_parameter() {
    // Loom's build sets a local of its own while the function runs, then the parameter from it.
    let result = param("Result", t("double"), "out");
    let held = prop(&built::out_local("Result"), t("double"));
    let code = vec![
        let_(0, local(held.clone()), math("Sin", vec![json!({"token": "Float", "value": 1.0})])),
        let_(20, out_local(result.clone()), local(held.clone())),
    ];
    let f = function("Wave", vec![result, held], code, 40);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![f]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         fn Wave(out Result: float) {\n    \
             Result = KismetMathLibrary.Sin(1.0)\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn a_waiting_handlers_variables_are_its_locals() {
    // Loom's build puts a custom event that waits in the event graph, where its locals are
    // variables of the Blueprint: its own `total` and the index of a `for`.
    let rate = prop("Rate", t("double"));
    let total = prop(&built::waiting_variable("Pulse", "total"), t("double"));
    let index = prop(&built::waiting_variable("Pulse", &Local::Index.name(1)), t("int"));
    let entry = int_param("EntryPoint", "in");
    let graph_code = vec![
        computed_jump(0, &entry),
        let_(10, member("BP_Shop", total.clone()), math("Sin", vec![member("BP_Shop", rate.clone())])),
        let_(20, member("BP_Shop", index.clone()), int(2)),
        let_(30, member("BP_Shop", rate.clone()), math("Multiply_DoubleDouble", vec![member("BP_Shop", total.clone()), math("Conv_IntToDouble", vec![member("BP_Shop", index.clone())])])),
    ];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry], graph_code, 50);
    let pulse = event(function("Pulse", vec![], vec![call_graph(10)], 15));
    let bp = blueprint("BP_Shop", vec![rate, total, index], json!({}), vec![graph, pulse]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Rate: float\n\n\
         event Pulse {\n    \
             let total = KismetMathLibrary.Sin(Rate)\n    \
             let arrayIndex: int = 2\n    \
             Rate = total * float(arrayIndex)\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn a_local_set_to_values_of_two_classes_is_declared_with_its_own_type() {
    // A local of Object set to a component and then to an actor is an Object, not the first
    // value's class.
    let held = prop("Held", object_ty("/Script/Engine.SceneComponent"));
    let other = prop("Other", object_ty("/Script/Engine.Actor"));
    let template = prop("Template", object_ty("/Script/CoreUObject.Object"));
    let seen = prop("Seen", object_ty("/Script/CoreUObject.Object"));
    let code = vec![
        let_(0, local(template.clone()), member("BP_Shop", held.clone())),
        let_(10, member("BP_Shop", seen.clone()), local(template.clone())),
        let_(20, local(template.clone()), member("BP_Shop", other.clone())),
        let_(30, member("BP_Shop", seen.clone()), local(template.clone())),
    ];
    let keep = function("Keep", vec![template], code, 40);
    let bp = blueprint("BP_Shop", vec![held, other, seen], json!({}), vec![keep]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    let Template: Object = Held\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_blueprint_sharing_a_name_with_a_class_of_the_project_is_named_by_its_path() {
    // The project has /Game/Lib/Copies, so a source naming Copies would be ambiguous.
    let copies = blueprint("Copies", vec![], json!({}), vec![]);
    let shop = blueprint("BP_Shop", vec![prop("Other", object_ty(&class("Copies")))], json!({}), vec![]);
    let lifted = lift(&db(), vec![copies, shop]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("var Other: /Game/Shop/Copies.Copies_C\n"), "{source}");
    compiles(&[source, source_of(&lifted, "/Game/Shop/Copies")]);
}

#[test]
fn a_waiting_handlers_locals_named_for_the_same_are_told_apart() {
    // The source's own `arrayIndex` and two `for` indices of the build's are three locals, which
    // would all be `arrayIndex`.
    let rate = prop("Rate", t("double"));
    let own = prop(&built::waiting_variable("Pulse", "arrayIndex"), t("int"));
    let first = prop(&built::waiting_variable("Pulse", &Local::Index.name(1)), t("int"));
    let second = prop(&built::waiting_variable("Pulse", &Local::Index.name(2)), t("int"));
    let entry = int_param("EntryPoint", "in");
    let sum = math("Add_IntInt", vec![member("BP_Shop", own.clone()), math("Add_IntInt", vec![member("BP_Shop", first.clone()), member("BP_Shop", second.clone())])]);
    let graph_code = vec![
        computed_jump(0, &entry),
        let_(10, member("BP_Shop", own.clone()), int(1)),
        let_(20, member("BP_Shop", first.clone()), int(2)),
        let_(30, member("BP_Shop", second.clone()), int(3)),
        let_(40, member("BP_Shop", rate.clone()), math("Conv_IntToDouble", vec![sum])),
    ];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry], graph_code, 60);
    let pulse = event(function("Pulse", vec![], vec![call_graph(10)], 15));
    let bp = blueprint("BP_Shop", vec![rate, own, first, second], json!({}), vec![graph, pulse]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    Rate = float(arrayIndex + (arrayIndex2 + arrayIndex3))\n"), "{source}");
    compiles(&[source]);
}

/// BP_Shop with the root the editor gives every actor Blueprint, and a function that sets `Held`
/// to `set`, read from its code.
fn with_default_root(set: Value) -> Asset {
    let held = prop("Held", object_ty("/Script/Engine.SceneComponent"));
    let root = prop("DefaultSceneRoot", object_ty("/Script/Engine.SceneComponent"));
    let keep = function("Keep", vec![], vec![let_(0, member("BP_Shop", held.clone()), set)], 20);
    let mut bp = blueprint("BP_Shop", vec![held, root], json!({}), vec![keep]);
    class_of(&mut bp).components = vec![loom_cooked::Component { subobjects: Default::default(), parent: None, name: "DefaultSceneRoot".into(), class: "/Script/Engine.SceneComponent".into(), values: Values::new() }];
    bp
}

#[test]
fn the_editors_default_root_is_left_to_the_build_unless_the_code_names_it() {
    let lifted = lift(&db(), vec![with_default_root(json!({"token": "NoObject"}))]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(!source.contains("component DefaultSceneRoot"), "{source}");
    compiles(&[source]);

    let root = prop("DefaultSceneRoot", object_ty("/Script/Engine.SceneComponent"));
    let lifted = lift(&db(), vec![with_default_root(member("BP_Shop", root))]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("component DefaultSceneRoot: SceneComponent\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_component_under_another_of_the_blueprints_own_says_so() {
    let mut bp = with_default_root(json!({"token": "NoObject"}));
    let scene = |name: &str, parent: &str| loom_cooked::Component { subobjects: Default::default(), parent: Some(parent.into()), name: name.into(), class: "/Script/Engine.SceneComponent".into(), values: Values::new() };
    class_of(&mut bp).components.extend([scene("Arm", "DefaultSceneRoot"), scene("Hand", "Arm")]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    // Under the editor's root it goes unasked; under another it says which.
    assert!(source.contains("component Arm: SceneComponent\ncomponent Hand: SceneComponent in Arm\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn the_editors_default_root_is_kept_with_the_scene_components_under_it() {
    let mut bp = with_default_root(json!({"token": "NoObject"}));
    let mesh = loom_cooked::Component { subobjects: Default::default(), parent: None, name: "Mesh".into(), class: "/Script/Engine.SceneComponent".into(), values: Values::new() };
    class_of(&mut bp).components.push(mesh);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    let (root, mesh) = (source.find("component DefaultSceneRoot: SceneComponent\n"), source.find("component Mesh: SceneComponent"));
    assert!(root.is_some_and(|r| mesh.is_some_and(|m| r < m)), "{source}");
    compiles(&[source]);
}

#[test]
fn a_custom_event_is_lifted_as_an_event_and_may_wait() {
    // Pulse jumps into the event graph, which waits a second and then destroys the actor.
    let entry = int_param("EntryPoint", "in");
    let latent = json!({
        "token": "StructConst",
        "structure": "/Script/Engine.LatentActionInfo",
        "fields": [
            {"token": "SkipOffset", "to": 40},
            int(1),
            {"token": "Name", "value": "ExecuteUbergraph_BP_Shop"},
            self_(),
        ],
    });
    let delay = at(10, call("/Script/Engine.KismetSystemLibrary:Delay", vec![self_(), json!({"token": "Float", "value": 1.0}), latent]));
    let graph_code = vec![computed_jump(0, &entry), delay, json!({"at": 30, "token": "Return"}), virtual_call(40, "K2_DestroyActor")];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry], graph_code, 60);
    let pulse = event(function("Pulse", vec![], vec![call_graph(10)], 15));
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![graph, pulse]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         event Pulse {\n    \
             KismetSystemLibrary.Delay(1.0)\n    \
             K2_DestroyActor()\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn a_custom_events_parameter_it_takes_by_const_reference_is_a_const_ref() {
    // A custom event made from a dispatcher's signature takes by const reference what the
    // dispatcher passes that way, and both are written so, which binds the one to the other.
    let signature = format!("{}:Scored__DelegateSignature", class("BP_Shop"));
    let scored = prop("Scored", json!({"kind": "dispatcher", "signature": signature}));
    let mut why = param("Why", t("string"), "ref");
    why["constant"] = json!(true);
    let sig = function("Scored__DelegateSignature", vec![why.clone()], vec![], 0);
    let entry = int_param("EntryPoint", "in");
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry.clone()], vec![computed_jump(0, &entry), json!({"at": 10, "token": "Return"})], 12);
    let pulse = event(function("Pulse", vec![why], vec![call_graph(10)], 15));
    let delegate = prop("K2Node_CreateDelegate_OutputDelegate", json!({"kind": "delegate", "signature": signature}));
    let code = vec![
        json!({"at": 0, "token": "BindDelegate", "function": "Pulse", "delegate": local(delegate.clone()), "object": self_()}),
        json!({"at": 10, "token": "AddMulticastDelegate", "dispatcher": member("BP_Shop", scored.clone()), "delegate": local(delegate.clone())}),
    ];
    let wire = function("Wire", vec![delegate], code, 20);
    let bp = blueprint("BP_Shop", vec![scored], json!({}), vec![sig, graph, pulse, wire]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("dispatcher Scored(Why: const ref string)\n"), "{source}");
    assert!(source.contains("event Pulse(Why: const ref string) {\n"), "{source}");
    assert!(source.contains("    Scored.bind(Pulse)\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_member_a_custom_event_sets_from_its_parameter_of_the_same_name_is_set_through_self() {
    // The event graph's copy of the parameter is the parameter, which a bare name is, so the
    // member is named through self.
    let note = prop("Note", t("string"));
    let entry = int_param("EntryPoint", "in");
    let held = prop("K2Node_CustomEvent_Note", t("string"));
    let graph_code = vec![computed_jump(0, &entry), let_(10, member("BP_Shop", note.clone()), local(held.clone())), json!({"at": 30, "token": "Return"})];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry, held.clone()], graph_code, 40);
    let stub_param = param("Note", t("string"), "in");
    let copy = json!({"token": "LetOnPersistentFrame", "variable": variable(&format!("{}:ExecuteUbergraph_BP_Shop", class("BP_Shop")), &held), "value": local(stub_param.clone())});
    let jot = event(function("Jot", vec![stub_param], vec![at(0, copy), at(5, call_graph(10))], 15));
    let bp = blueprint("BP_Shop", vec![note], json!({}), vec![graph, jot]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("event Jot(Note: string) {\n    self.Note = Note\n}\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_local_one_handler_reads_first_is_the_blueprints_variable_in_every_handler() {
    // ReceiveBeginPlay sets the graph's local, and Pulse reads it before setting it, so both use
    // the Blueprint's variable: a local in ReceiveBeginPlay would leave Pulse reading nothing.
    let rate = prop("Rate", t("double"));
    let entry = int_param("EntryPoint", "in");
    let held = prop("CallFunc_Sin_ReturnValue", t("double"));
    let graph_code = vec![
        computed_jump(0, &entry),
        let_(10, local(held.clone()), math("Sin", vec![member("BP_Shop", rate.clone())])),
        jump(20, 60),
        let_(30, member("BP_Shop", rate.clone()), local(held.clone())),
        jump(40, 60),
    ];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry, held], graph_code, 60);
    let begin_play = protected_event(function("ReceiveBeginPlay", vec![], vec![call_graph(10)], 15));
    let pulse = event(function("Pulse", vec![], vec![call_graph(30)], 15));
    let bp = blueprint("BP_Shop", vec![rate], json!({}), vec![graph, begin_play, pulse]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Rate: float\n\
         private var sin: float\n\n\
         event Pulse {\n    \
             Rate = sin\n\
         }\n\n\
         on ReceiveBeginPlay {\n    \
             sin = KismetMathLibrary.Sin(Rate)\n\
         }\n"
    );
    compiles(&[source]);
}

/// BPI_Counter, a Blueprint Interface with one function: Count(of, out found) -> int.
fn counter_interface() -> Asset {
    let params = vec![param("of", t("string"), "in"), param("found", t("bool"), "out"), int_param("ReturnValue", "return")];
    let count = event(function("Count", params, vec![], 0));
    let mut bpi = blueprint("BPI_Counter", vec![], json!({}), vec![count]);
    class_of(&mut bpi).parent = "/Script/CoreUObject.Interface".into();
    bpi
}

#[test]
fn a_call_through_an_interface_value_loom_built_is_the_call() {
    // Loom builds a call through an interface value as a Message node, which casts the value's
    // object back to the interface, calls through the cast, and on failure sets the outputs to
    // their zeros and goes on after the call.
    let interface = class("BPI_Counter");
    let thing = param("thing", json!({"kind": "interface", "class": interface}), "in");
    let seen = prop("Seen", t("bool"));
    let object = prop("CallFunc_Conv_InterfaceToObject_ReturnValue", object_ty("/Script/CoreUObject.Object"));
    let cast = prop("K2Node_DynamicCast_AsBPI_Counter", json!({"kind": "interface", "class": interface}));
    let ok = prop("K2Node_DynamicCast_bSuccess", t("bool"));
    let got = prop("CallFunc_Count_found", t("bool"));
    let counted = int_prop("CallFunc_Count_ReturnValue");
    let through = json!({
        "token": "Context",
        "fail_silent": false,
        "object": {"token": "InterfaceContext", "value": local(cast.clone())},
        "member": call(&format!("{interface}:Count"), vec![string("wood"), local(got.clone())]),
    });
    let code = vec![
        let_(0, local(object.clone()), call("/Script/Engine.KismetSystemLibrary:Conv_InterfaceToObject", vec![local(thing.clone())])),
        let_(10, local(cast.clone()), json!({"token": "ObjectToInterface", "interface": interface, "value": local(object.clone())})),
        let_(20, local(ok.clone()), json!({"token": "Cast", "conversion": "interface_to_bool", "value": local(cast.clone())})),
        jump_if_not(30, local(ok.clone()), 70),
        let_(40, local(counted.clone()), through),
        let_(50, member("BP_Shop", seen.clone()), local(got.clone())),
        jump(60, 100),
        let_(70, local(counted.clone()), int(0)),
        let_(80, local(got.clone()), boolean(false)),
        jump(90, 50),
    ];
    let ask = function("Ask", vec![thing, object, cast, ok, got, counted], code, 100);
    let bp = blueprint("BP_Shop", vec![seen], json!({}), vec![ask]);

    let lifted = lift(&db(), vec![counter_interface(), bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("fn Ask(thing: BPI_Counter) {\n    let count = thing.Count(\"wood\")\n    Seen = count.found\n}\n"), "{source}");
    compiles(&[source_of(&lifted, "/Game/Shop/BPI_Counter"), source]);
}

#[test]
fn an_interface_its_implementation_and_a_call_through_it_are_lifted() {
    // BP_Shop implements BPI_Counter's Count, and Ask calls it on any object through the
    // interface, reading its output and its value.
    let of = param("of", t("string"), "in");
    let found = param("found", t("bool"), "out");
    let ret = int_param("ReturnValue", "return");
    let code = vec![let_(0, out_local(found.clone()), boolean(true)), let_(10, out_local(ret.clone()), int(1))];
    let count = event(function("Count", vec![of, found, ret], code, 20));

    let thing = param("thing", object_ty("/Script/CoreUObject.Object"), "in");
    let seen = prop("Seen", t("bool"));
    let got = prop("CallFunc_Count_found", t("bool"));
    let counted = int_prop("CallFunc_Count_ReturnValue");
    let interface = class("BPI_Counter");
    let through = json!({
        "token": "Context",
        "fail_silent": false,
        "object": {"token": "InterfaceContext", "value": {"token": "ObjectToInterface", "interface": interface, "value": local(thing.clone())}},
        "member": call(&format!("{interface}:Count"), vec![string("wood"), local(got.clone())]),
    });
    let code = vec![let_(0, local(counted.clone()), through), let_(30, member("BP_Shop", seen.clone()), local(got.clone()))];
    let ask = function("Ask", vec![thing, got, counted], code, 40);

    let mut bp = blueprint("BP_Shop", vec![seen], json!({}), vec![count, ask]);
    class_of(&mut bp).interfaces = vec![class("BPI_Counter")];

    let lifted = lift(&db(), vec![counter_interface(), bp]).unwrap();
    let bpi = source_of(&lifted, "/Game/Shop/BPI_Counter");
    assert_eq!(bpi, "interface BPI_Counter at /Game/Shop/BPI_Counter {\n    fn Count(of: string, out found: bool) -> int\n}\n");
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        shop,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\
         implements BPI_Counter\n\n\
         var Seen: bool\n\n\
         fn Ask(thing: Object) {\n    \
             let count2 = cast(thing, BPI_Counter).Count(\"wood\")\n    \
             Seen = count2.found\n\
         }\n\n\
         on Count(of: string, out found: bool) -> int {\n    \
             found = true\n    \
             let result: int = 1\n    \
             return result\n\
         }\n"
    );
    compiles(&[bpi, shop]);
}

#[test]
fn an_interfaces_event_implemented_in_the_event_graph_is_its_handler() {
    let use_ = event(function("Use", vec![], vec![], 0));
    let mut bpi = blueprint("BPI_Usable", vec![], json!({}), vec![use_]);
    class_of(&mut bpi).parent = "/Script/CoreUObject.Interface".into();

    let entry = int_param("EntryPoint", "in");
    let graph_code = vec![computed_jump(0, &entry), virtual_call(10, "K2_DestroyActor")];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry], graph_code, 20);
    let stub = event(function("Use", vec![], vec![call_graph(10)], 15));
    let mut bp = blueprint("BP_Shop", vec![], json!({}), vec![graph, stub]);
    class_of(&mut bp).interfaces = vec![class("BPI_Usable")];

    let lifted = lift(&db(), vec![bpi, bp]).unwrap();
    let bpi = source_of(&lifted, "/Game/Shop/BPI_Usable");
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(shop, "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\nimplements BPI_Usable\n\non Use {\n    K2_DestroyActor()\n}\n");
    compiles(&[bpi, shop]);
}

/// A user-defined struct's field, whose stored name carries its index and a guid.
fn field(ty: Value, name: &str, index: u32) -> Value {
    prop(&format!("{name}_{index}_0123456789ABCDEF0123456789ABCDEF"), ty)
}

fn stock_struct() -> Asset {
    let count = field(t("int"), "Count", 2);
    let label = field(t("string"), "Label", 5);
    let defaults = values(json!({count["name"].as_str().unwrap(): 3, label["name"].as_str().unwrap(): ""}));
    let fields = vec![count, label].into_iter().map(|f| serde_json::from_value(f).unwrap()).collect();
    Asset::Struct(loom_cooked::Struct { path: format!("{FOLDER}/S_Stock"), fields, defaults })
}

fn season_enum() -> Asset {
    let value = |name: &str, value: i64, label: Option<&str>| loom_cooked::EnumValue { name: name.to_string(), value, label: label.map(|l| loom_cooked::TextValue::Source(l.to_string())) };
    Asset::Enum(loom_cooked::Enum {
        path: format!("{FOLDER}/E_Season"),
        values: vec![value("NewEnumerator0", 0, Some("Spring")), value("NewEnumerator1", 1, Some("Summer"))],
    })
}

#[test]
fn a_struct_and_an_enum_lift_and_a_blueprint_uses_them() {
    let season = prop("Season", byte_enum_ty(&format!("{FOLDER}/E_Season.E_Season")));
    let stock = prop("Stock", struct_ty(&format!("{FOLDER}/S_Stock.S_Stock")));
    let defaults = json!({"Season": "NewEnumerator1", "Stock": {"Count_2_0123456789ABCDEF0123456789ABCDEF": 7}});
    let bp = blueprint("BP_Shop", vec![season, stock], defaults, vec![]);

    let lifted = lift(&db(), vec![bp, stock_struct(), season_enum()]).unwrap();
    let structure = source_of(&lifted, "/Game/Shop/S_Stock");
    let enumeration = source_of(&lifted, "/Game/Shop/E_Season");
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(structure, "struct S_Stock at /Game/Shop/S_Stock {\n    Count: int = 3\n    Label: string\n}\n");
    // Each value keeps the name the editor made, which Blueprints hold it by, and is shown by its label.
    assert_eq!(enumeration, "enum E_Season at /Game/Shop/E_Season {\n    NewEnumerator0 \"Spring\"\n    NewEnumerator1 \"Summer\"\n}\n");
    assert_eq!(
        shop,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Season: E_Season = E_Season.NewEnumerator1\n\
         var Stock: S_Stock = S_Stock(Count: 7)\n"
    );
    compiles(&[shop, structure, enumeration]);
}

#[test]
fn a_struct_and_an_enum_sharing_a_name_with_another_inputs_are_named_by_their_paths() {
    // Another mod's folder holds a struct and an enum of the same names, so a source naming
    // S_Stock or E_Season would be ambiguous.
    let moved = |asset: Asset| match asset {
        Asset::Struct(s) => Asset::Struct(loom_cooked::Struct { path: "/Game/Other/S_Stock".into(), ..s }),
        Asset::Enum(e) => Asset::Enum(loom_cooked::Enum { path: "/Game/Other/E_Season".into(), ..e }),
        other => other,
    };
    let stock_ty = struct_ty(&format!("{FOLDER}/S_Stock.S_Stock"));
    let season_ty = byte_enum_ty(&format!("{FOLDER}/E_Season.E_Season"));
    let season = prop("Season", season_ty.clone());
    let stock = prop("Stock", stock_ty.clone());
    let stocks = prop("Stocks", json!({"kind": "map", "key": t("string"), "value": stock_ty.clone()}));
    let seasons = prop("Seasons", array_ty(season_ty));
    let defaults = json!({"Season": "NewEnumerator1", "Stock": {"Count_2_0123456789ABCDEF0123456789ABCDEF": 7}});
    let bp = blueprint("BP_Shop", vec![season, stock, stocks, seasons], defaults, vec![]);

    let lifted = lift(&db(), vec![bp, stock_struct(), season_enum(), moved(stock_struct()), moved(season_enum())]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        shop,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Season: /Game/Shop/E_Season.E_Season = `/Game/Shop/E_Season.E_Season`.NewEnumerator1\n\
         var Stock: /Game/Shop/S_Stock.S_Stock = /Game/Shop/S_Stock.S_Stock(Count: 7)\n\
         var Stocks: map<string, /Game/Shop/S_Stock.S_Stock>\n\
         var Seasons: array</Game/Shop/E_Season.E_Season>\n"
    );
    let mut sources = vec![shop];
    sources.extend(["/Game/Shop/S_Stock", "/Game/Shop/E_Season", "/Game/Other/S_Stock", "/Game/Other/E_Season"].map(|p| source_of(&lifted, p)));
    compiles(&sources);
}

#[test]
fn a_native_type_the_project_lacks_fails_only_its_own_asset() {
    // The Blueprint holds a sprite, from a module the test types do not have.
    let owner = prop("Owner", object_ty("/Script/Paper2D.PaperSprite"));
    let bp = blueprint("BP_Shop", vec![owner], json!({}), vec![]);

    let lifted = lift(&db(), vec![bp, season_enum()]).unwrap();
    let failed = lifted.iter().find(|l| l.path == "/Game/Shop/BP_Shop").unwrap();
    let err = format!("{:#}", failed.source.as_ref().unwrap_err());
    assert!(err.contains("lifting /Game/Shop/BP_Shop"), "{err}");
    assert!(err.contains("variable Owner"), "{err}");
    assert!(err.contains("/Script/Paper2D.PaperSprite"), "{err}");
    let enumeration = source_of(&lifted, "/Game/Shop/E_Season");
    compiles(&[enumeration]);
}

/// What lifting a Blueprint gave, which must be a failure naming a type the project lacks.
#[track_caller]
fn fails_for_lacking(bp: Asset, path: &str) {
    let lifted = lift(&db(), vec![bp]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains(&format!("the project lacks it: {path}, which the project's types do not have")), "{err}");
    let refused = crate::lift::Refused::of(lifted[0].source.as_ref().unwrap_err()).expect("a refusal");
    assert_eq!(refused.kind, crate::lift::Refusal::Missing);
}

#[test]
fn a_native_type_the_project_lacks_fails_wherever_it_is_used() {
    // As the parent.
    let mut bp = blueprint("BP_Shop", vec![], json!({}), vec![]);
    class_of(&mut bp).parent = "/Script/Paper2D.PaperSprite".into();
    fails_for_lacking(bp, "/Script/Paper2D.PaperSprite");

    // As the class of a cast.
    let seen = prop("Seen", object_ty("/Script/Engine.Actor"));
    let cast = json!({"token": "DynamicCast", "class": "/Script/Paper2D.PaperSprite", "value": member("BP_Shop", seen.clone())});
    let code = vec![let_(0, member("BP_Shop", seen.clone()), cast)];
    let bp = blueprint("BP_Shop", vec![seen], json!({}), vec![function("Look", vec![], code, 20)]);
    fails_for_lacking(bp, "/Script/Paper2D.PaperSprite");

    // As a struct value passed straight to a call, with no variable of its type.
    let pair = json!({"token": "StructConst", "structure": "/Script/Missing.Pair", "fields": []});
    let rate = prop("Rate", t("double"));
    let code = vec![let_(0, member("BP_Shop", rate.clone()), math("Sin", vec![pair]))];
    let bp = blueprint("BP_Shop", vec![rate], json!({}), vec![function("Go", vec![], code, 20)]);
    fails_for_lacking(bp, "/Script/Missing.Pair");

    // As the class a function is called on.
    let go = at(0, call("/Script/Missing.MissingLibrary:Go", vec![]));
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![function("Go", vec![], vec![go], 20)]);
    fails_for_lacking(bp, "/Script/Missing.MissingLibrary");

    // As a class written as a value.
    let made = prop("Made", object_ty("/Script/CoreUObject.Object"));
    let spawn = call("/Script/Engine.GameplayStatics:SpawnObject", vec![json!({"token": "Object", "path": "/Script/Paper2D.PaperSprite"}), self_()]);
    let code = vec![let_(0, member("BP_Shop", made.clone()), spawn)];
    let bp = blueprint("BP_Shop", vec![made], json!({}), vec![function("Make", vec![], code, 20)]);
    fails_for_lacking(bp, "/Script/Paper2D.PaperSprite");
}

#[test]
fn a_class_a_variable_is_named_after_is_cast_to_by_its_path() {
    // A variable called Controller, of the class Controller: a bare Controller in a function is
    // the variable, so a cast to the class names it by its path.
    let controller = prop("Controller", object_ty("/Script/Engine.Controller"));
    let seen = prop("Seen", object_ty("/Script/Engine.Actor"));
    let cast = json!({"token": "DynamicCast", "class": "/Script/Engine.Controller", "value": member("BP_Shop", seen.clone())});
    let code = vec![let_(0, member("BP_Shop", controller.clone()), cast)];
    let bp = blueprint("BP_Shop", vec![controller, seen], json!({}), vec![function("Look", vec![], code, 20)]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Controller: Controller\n\
         var Seen: Actor\n\n\
         fn Look() {\n    \
             Controller = cast(Seen, `/Script/Engine.Controller`)\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn a_member_a_parameter_is_named_after_is_read_through_self() {
    // A variable and an out parameter both called Label: a bare Label in the function is the
    // parameter, so the variable is read as self.Label.
    let label = prop("Label", t("string"));
    let out = param("Label", t("string"), "out");
    let code = vec![let_(0, out_local(out.clone()), member("BP_Shop", label.clone()))];
    let bp = blueprint("BP_Shop", vec![label], json!({}), vec![function("Name", vec![out], code, 20)]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Label: string\n\n\
         fn Name(out Label: string) {\n    \
             Label = self.Label\n\
         }\n"
    );
    compiles(&[source]);
}

/// A widget Blueprint, WBP_Panel, and BP_Shop, whose Open makes one with the owning player given,
/// and which has a variable Player.
fn panel_and_shop(player: Value) -> Vec<Asset> {
    let mut panel = blueprint("WBP_Panel", vec![], json!({}), vec![]);
    class_of(&mut panel).widget = true;
    class_of(&mut panel).parent = "/Script/UMG.UserWidget".into();
    let panel_class = class("WBP_Panel");
    let shown = prop("Shown", object_ty(&panel_class));
    let create = call("/Script/UMG.WidgetBlueprintLibrary:Create", vec![self_(), json!({"token": "Object", "path": panel_class}), player]);
    let code = vec![let_(0, member("BP_Shop", shown.clone()), create)];
    let shop = blueprint("BP_Shop", vec![shown, player_var()], json!({}), vec![function("Open", vec![], code, 20)]);
    vec![panel, shop]
}

fn player_var() -> Value {
    prop("Player", object_ty("/Script/Engine.PlayerController"))
}

#[test]
fn an_object_spawned_from_its_class_is_construct() {
    // What a Construct Object from Class node compiles to: a call of SpawnObject with the class
    // and the outer.
    let made = prop("Made", object_ty("/Script/UMG.HorizontalBox"));
    let spawn = call("/Script/Engine.GameplayStatics:SpawnObject", vec![json!({"token": "Object", "path": "/Script/UMG.HorizontalBox"}), self_()]);
    let code = vec![let_(0, member("BP_Shop", made.clone()), spawn)];
    let bp = blueprint("BP_Shop", vec![made], json!({}), vec![function("Make", vec![], code, 20)]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("    Made = construct(HorizontalBox, self)\n"), "{shop}");
    compiles(&[shop]);
}

/// What a Spawn Actor from Class node of a class compiles to: the transform it is given, copied,
/// the begin of the spawn, `between`, the transform given again, and the finish, whose value goes
/// to Spawned.
fn spawner(spawns: &str, between: Vec<Value>) -> Asset {
    let spawned = prop("Spawned", object_ty("/Script/Engine.Actor"));
    let place = prop("Place", struct_ty("/Script/CoreUObject.Transform"));
    let transform = prop("CallFunc_Place_Copy", struct_ty("/Script/CoreUObject.Transform"));
    let begun = prop("CallFunc_BeginDeferredActorSpawnFromClass_ReturnValue", object_ty("/Script/Engine.Actor"));
    let get_transform = || member("BP_Shop", place.clone());
    let begin = call(
        "/Script/Engine.GameplayStatics:BeginDeferredActorSpawnFromClass",
        vec![self_(), json!({"token": "Object", "path": spawns}), local(transform.clone()), byte(1), json!({"token": "NoObject"}), byte(1)],
    );
    let finish = call("/Script/Engine.GameplayStatics:FinishSpawningActor", vec![local(begun.clone()), local(transform.clone()), byte(1)]);
    let mut code = vec![let_(0, local(transform.clone()), get_transform()), let_(20, local(begun.clone()), begin)];
    code.extend(between);
    code.extend([let_(60, local(transform.clone()), get_transform()), let_(80, member("BP_Shop", spawned.clone()), finish)]);
    blueprint("BP_Shop", vec![spawned, place], json!({}), vec![function("Drop", vec![transform, begun], code, 100)])
}

#[test]
fn an_actor_spawned_from_its_class_is_spawn() {
    let lifted = lift(&db(), vec![spawner("/Script/Engine.Actor", vec![])]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(
        shop.contains("fn Drop() {\n    Spawned = spawn(Actor, Place, ESpawnActorCollisionHandlingMethod.AlwaysSpawn, none, ESpawnActorScaleMethod.MultiplyWithRoot)\n}\n"),
        "{shop}"
    );
    // It builds the node it was compiled from, of the class it spawns.
    let built = compile_together(&[shop]).unwrap_or_else(|e| panic!("{e}\n{shop}"));
    let node = serde_json::json!({"class": crate::nodes::SPAWN_ACTOR_NODE.class});
    assert!(built[0].contains(&node.to_string()[1..node.to_string().len() - 1]), "{}", built[0]);
    assert!(built[0].contains(r#"{"pin":"Class","value":"/Script/Engine.Actor"}"#), "{}", built[0]);
}

#[test]
fn a_property_set_by_name_on_an_actor_before_it_finishes_spawning_is_given_to_spawn() {
    // A property the class exposes on spawn is a pin of the node, which the compiler sets on the
    // begun actor by name.
    let car = exposed(editable(prop("Car", object_ty("/Script/Engine.Actor"))));
    let rig = blueprint("BP_Rig", vec![car], json!({}), vec![]);
    let begun = prop("CallFunc_BeginDeferredActorSpawnFromClass_ReturnValue", object_ty("/Script/Engine.Actor"));
    let set = at(40, call("/Script/Engine.KismetSystemLibrary:SetObjectPropertyByName", vec![local(begun), json!({"token": "Name", "value": "Car"}), self_()]));
    let lifted = lift(&db(), vec![rig, spawner(&class("BP_Rig"), vec![set])]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("Spawned = spawn(BP_Rig, Place, ESpawnActorCollisionHandlingMethod.AlwaysSpawn, none, ESpawnActorScaleMethod.MultiplyWithRoot, Car: self)\n"), "{shop}");
    // The rig keeps its variable exposed on spawn, so the node it builds has the pin.
    let rig = source_of(&lifted, "/Game/Shop/BP_Rig");
    assert!(rig.contains("editable spawn var Car: Actor\n"), "{rig}");
    let built = compile_together(&[shop, rig]).unwrap_or_else(|e| panic!("{e}\n{shop}"));
    assert!(built[0].contains(r#""from":"Drop/self3.self","to":"Drop/spawn2.Car""#), "{}", built[0]);
}

#[test]
fn a_property_set_by_name_on_a_new_widget_is_given_to_create_widget() {
    // A widget's property exposed on spawn is a pin of Create Widget, which the compiler sets on
    // the new widget by name after the call.
    let mut panel = blueprint("WBP_Panel", vec![exposed(editable(prop("Owner", object_ty("/Script/Engine.Actor"))))], json!({}), vec![]);
    class_of(&mut panel).widget = true;
    class_of(&mut panel).parent = "/Script/UMG.UserWidget".into();
    let panel_class = class("WBP_Panel");
    let made = prop("CallFunc_Create_ReturnValue", object_ty(&panel_class));
    let shown = prop("Shown", object_ty(&panel_class));
    let create = call("/Script/UMG.WidgetBlueprintLibrary:Create", vec![self_(), json!({"token": "Object", "path": panel_class}), json!({"token": "NoObject"})]);
    let code = vec![
        let_(0, local(made.clone()), create),
        at(40, call("/Script/Engine.KismetSystemLibrary:SetObjectPropertyByName", vec![local(made.clone()), json!({"token": "Name", "value": "Owner"}), self_()])),
        let_(80, member("BP_Shop", shown.clone()), local(made.clone())),
    ];
    let shop = blueprint("BP_Shop", vec![shown], json!({}), vec![function("Open", vec![made], code, 100)]);
    let lifted = lift(&db(), vec![panel, shop]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("    Shown = create_widget(WBP_Panel, Owner: self)\n"), "{shop}");
    let panel = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(panel.contains("editable spawn var Owner: Actor\n"), "{panel}");
    compiles(&[shop, panel]);
}

#[test]
fn a_property_a_class_does_not_expose_on_spawn_is_refused_by_name() {
    let rig = "blueprint BP_Rig : Actor at /Game/Shop/BP_Rig\nvar Car: Actor\n";
    let shop = "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\nfn Drop(at: Transform) {\n    spawn(BP_Rig, at, Car: self)\n}\n";
    let err = compile_together(&[shop, rig]).unwrap_err().to_string();
    assert!(err.contains("BP_Rig_C does not expose Car on spawn"), "{err}");
}

#[test]
fn a_pure_function_that_fills_its_own_local_is_pure() {
    // Loom's build fills a local array with calls of the array library on it, which change only
    // the function's own local.
    let names = prop("Names", array_ty(t("string")));
    let out = param("Out", array_ty(t("string")), "out");
    let array = |function: &str, args: Vec<Value>| {
        json!({"token": "Context", "object": {"token": "Object", "path": "/Script/Engine.Default__KismetArrayLibrary"}, "member": call(&format!("/Script/Engine.KismetArrayLibrary:{function}"), args), "fail_silent": false})
    };
    let added = prop("CallFunc_Array_Add_ReturnValue", t("int"));
    let code = vec![
        at(0, array("Array_Clear", vec![local(names.clone())])),
        let_(30, local(added.clone()), array("Array_Add", vec![local(names.clone()), string("a")])),
        let_(60, out_local(out.clone()), local(names.clone())),
    ];
    let mut f = function("Names", vec![out, editable(names), added], code, 80);
    f["pure"] = json!(true);
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![], json!({}), vec![f])]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("pure fn Names("), "{shop}");
    compiles(&[shop]);
}

#[test]
fn an_actor_read_before_it_finishes_spawning_is_not_lifted_yet() {
    let begun = prop("CallFunc_BeginDeferredActorSpawnFromClass_ReturnValue", object_ty("/Script/Engine.Actor"));
    let read = let_(40, member("BP_Shop", prop("Spawned", object_ty("/Script/Engine.Actor"))), local(begun));
    let lifted = lift(&db(), vec![spawner("/Script/Engine.Actor", vec![read])]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains("before it finishes spawning"), "{err}");
    let refused = crate::lift::Refused::of(lifted[0].source.as_ref().unwrap_err()).expect("a refusal");
    assert_eq!(refused.kind, crate::lift::Refusal::NotYet);
}

/// A widget Blueprint with its variables and functions, its tree holding `tree`.
fn widget_bp(name: &str, vars: Vec<Value>, functions: Vec<Value>, tree: Option<Value>) -> Asset {
    let mut bp = blueprint(name, vars, json!({}), functions);
    let source = class_of(&mut bp);
    source.widget = true;
    source.parent = "/Script/UMG.UserWidget".into();
    source.widget_tree = tree.map(|t| serde_json::from_value(t).unwrap());
    bp
}

#[test]
fn a_widget_tree_whose_only_widget_is_loom_s_root_canvas_is_a_canvas() {
    // A widget Blueprint an earlier Loom built, which made the root canvas with nothing on it.
    let tree = json!({"name": built::canvas(), "class": "/Script/UMG.CanvasPanel", "values": {}});
    let lifted = lift(&db(), vec![widget_bp("WBP_Host", vec![], vec![], Some(tree))]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/WBP_Host");
    assert_eq!(source, "blueprint WBP_Host : UserWidget at /Game/Shop/WBP_Host\n\ncanvas\n");
    let built = compile_together(&[&source]).unwrap();
    assert!(built[0].contains(r#"{"op":"canvas"}"#), "{}", built[0]);
}

#[test]
fn a_widget_blueprints_class_setting_is_a_setting() {
    let mut panel = widget_bp("WBP_Panel", vec![], vec![], None);
    class_of(&mut panel).settings = values(json!({"bCanCallInitializedWithoutPlayerContext": true}));
    let lifted = lift(&db(), vec![panel]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(source.contains("\nsetting bCanCallInitializedWithoutPlayerContext = true\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn an_overrides_parameter_the_parent_passes_by_const_reference_is_by_value() {
    // The compiled override takes MouseEvent by reference, which the parent takes by const
    // reference, as a source passes a value.
    let reply = "/Script/UMG.EventReply";
    let params = vec![
        param("MyGeometry", struct_ty("/Script/SlateCore.Geometry"), "in"),
        param("MouseEvent", struct_ty("/Script/SlateCore.PointerEvent"), "ref"),
        param("ReturnValue", struct_ty(reply), "return"),
    ];
    let ret = params[2].clone();
    let code = vec![let_(0, out_local(ret), json!({"token": "StructConst", "structure": reply, "fields": []}))];
    let down = overriding(event(function("OnMouseButtonDown", params, code, 20)));
    let lifted = lift(&db(), vec![widget_bp("WBP_Panel", vec![], vec![down], None)]).unwrap();
    let panel = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(panel.contains("on OnMouseButtonDown(MyGeometry: Geometry, MouseEvent: PointerEvent) -> EventReply {"), "{panel}");
    compiles(&[panel]);
}

#[test]
fn a_function_loom_built_a_bound_event_handler_into_is_that_handler() {
    // Loom's build compiles `on Go.OnClicked` into Loom_On_Go_OnClicked, which the bound event's
    // stub only calls.
    let go = prop("Go", object_ty("/Script/UMG.Button"));
    let clicks = int_prop("Clicks");
    let code = vec![let_(0, member("WBP_Panel", clicks.clone()), int(1))];
    let handler = function(&built::bound_function("Go", "OnClicked"), vec![], code, 20);
    let tree = json!({"name": "Go", "class": "/Script/UMG.Button", "values": {}});
    let lifted = lift(&db(), vec![widget_bp("WBP_Panel", vec![go, clicks], vec![handler], Some(tree))]).unwrap();
    let panel = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(panel.contains("on Go.OnClicked {\n    Clicks = 1\n}\n"), "{panel}");
    compiles(&[panel]);
}

#[test]
fn a_widget_of_another_blueprint_of_the_input_sets_that_blueprints_variable() {
    // The tree comes before the Blueprint whose variable its widget sets.
    let tree = json!({"name": "Trouble", "class": class("WBP_Status"), "values": {"ChipHeight": 4.0}});
    let shop = widget_bp("WBP_Shop", vec![prop("Trouble", object_ty(&class("WBP_Status")))], vec![], Some(tree));
    let status = widget_bp("WBP_Status", vec![editable(prop("ChipHeight", t("double")))], vec![], None);
    let lifted = lift(&db(), vec![shop, status]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/WBP_Shop");
    assert!(shop.contains("widget Trouble: WBP_Status(ChipHeight: 4.0)\n"), "{shop}");
}

#[test]
fn a_widget_in_a_named_slot_is_written_in_a_slot_of_its_user_widget() {
    // WBP_Frame's named slot Body holds WBP_Shop's button, which the frame instance binds and no
    // panel's slot holds.
    // A widget of a Blueprint class is one under the project's instanced class paths, /Game/Lib.
    let frame_class = "/Game/Lib/WBP_Frame.WBP_Frame_C";
    let tree = json!({
        "name": "Frame",
        "class": frame_class,
        "values": {},
        "named_slots": [{"name": "Body", "content": {"name": "Go", "class": "/Script/UMG.Button", "values": {}}}],
    });
    let shop = widget_bp("WBP_Shop", vec![prop("Frame", object_ty(frame_class)), prop("Go", object_ty("/Script/UMG.Button"))], vec![], Some(tree));
    let mut frame = widget_bp("WBP_Frame", vec![], vec![], None);
    class_of(&mut frame).path = "/Game/Lib/WBP_Frame".into();
    let lifted = lift(&db(), vec![shop, frame]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/WBP_Shop");
    assert!(shop.contains("widget Frame: WBP_Frame {\n    slot Body {\n        widget Go: Button\n    }\n}\n"), "{shop}");
    let built = compile_together(&[shop, source_of(&lifted, "/Game/Lib/WBP_Frame")]).unwrap_or_else(|e| panic!("{e}\n{shop}"));
    let ops = built.iter().find(|b| b.contains("WBP_Shop")).expect("WBP_Shop's ops");
    assert!(ops.contains(r#""name":"Go","class":"/Script/UMG.Button","parent":"Frame","named_slot":"Body""#), "{ops}");
}

#[test]
fn a_named_slots_guid_is_left_to_the_editor() {
    // The editor makes each NamedSlot a SlotGuid, which a convert of a built Blueprint reads.
    let tree = json!({"name": "Body", "class": "/Script/UMG.NamedSlot", "values": {"SlotGuid": {"A": 701057729, "B": -1382921804, "C": -1518320941, "D": 1463652928}}});
    let frame = widget_bp("WBP_Frame", vec![prop("Body", object_ty("/Script/UMG.NamedSlot"))], vec![], Some(tree));
    let lifted = lift(&db(), vec![frame]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/WBP_Frame");
    assert!(source.contains("widget Body: NamedSlot\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_named_slot_binding_given_as_a_value_is_refused() {
    let tree = json!({"name": "Frame", "class": class("WBP_Frame"), "values": {"NamedSlotBindings": [{"Name": "Body", "Content": "/Game/Shop/WBP_Shop.WBP_Shop_C:WidgetTree.Go"}]}});
    let shop = widget_bp("WBP_Shop", vec![prop("Frame", object_ty(&class("WBP_Frame")))], vec![], Some(tree));
    let lifted = lift(&db(), vec![shop, widget_bp("WBP_Frame", vec![], vec![], None)]).unwrap();
    let failed = lifted.iter().find(|l| l.path == "/Game/Shop/WBP_Shop").expect("WBP_Shop");
    let err = format!("{:#}", failed.source.as_ref().unwrap_err());
    assert!(err.contains("NamedSlotBindings as a value"), "{err}");
}

#[test]
fn a_call_of_an_event_no_blueprint_can_call_fails_its_asset() {
    // The compiler refuses it but as the parent's version, so the mod's project let a Blueprint
    // call it where the project's types do not.
    let code = vec![at(0, call("/Script/Engine.Actor:ReceiveBeginPlay", vec![]))];
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![], json!({}), vec![function("Start", vec![], code, 10)])]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains("Actor.ReceiveBeginPlay, which the project's types make an event no Blueprint can call"), "{err}");
    let refused = crate::lift::Refused::of(lifted[0].source.as_ref().unwrap_err()).expect("a refusal");
    assert_eq!(refused.kind, crate::lift::Refusal::Missing);
}

#[test]
fn a_struct_field_of_an_integer_no_blueprint_reads_fails_its_asset() {
    let width = json!({"kind": "sized", "width": "uint16"});
    let cell = json!({"token": "StructMember", "variable": {"owner": "/Script/Test.Cell", "name": "Bits", "property": {"name": "Bits", "type": width}}, "value": member("BP_Shop", prop("Place", struct_ty("/Script/CoreUObject.Transform")))});
    let code = vec![let_(0, member("BP_Shop", int_prop("Seen")), cell)];
    let bp = blueprint("BP_Shop", vec![int_prop("Seen"), prop("Place", struct_ty("/Script/CoreUObject.Transform"))], json!({}), vec![function("Read", vec![], code, 30)]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains("Cell's Bits, which the project's types make a uint16, which no Blueprint can read"), "{err}");
}

#[test]
fn an_empty_root_canvas_that_sets_values_of_its_own_is_written_as_the_root() {
    // A root canvas with nothing on it but its own visibility, which the canvas loom makes would
    // not have.
    let tree = json!({"name": "CanvasPanel_65", "class": "/Script/UMG.CanvasPanel", "values": {"Visibility": "HitTestInvisible"}});
    let lifted = lift(&db(), vec![widget_bp("WBP_Panel", vec![], vec![], Some(tree))]).unwrap();
    let panel = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(panel.contains("widget CanvasPanel_65: CanvasPanel(Visibility: ESlateVisibility.HitTestInvisible)\n"), "{panel}");
    // A widget on that canvas keeps its layout in its slot, since `at` places one on the canvas
    // loom makes alone.
    let held = json!({"name": "CanvasPanel_27", "class": "/Script/UMG.CanvasPanel", "values": {"Visibility": "Visible"}, "slots": [
        {"class": "/Script/UMG.CanvasPanelSlot", "values": {"LayoutData": {"Offsets": {"Left": 0.0, "Top": 0.0, "Right": 720.0, "Bottom": 720.0}}}, "content": {"name": "Row", "class": "/Script/UMG.HorizontalBox", "values": {}}}
    ]});
    let lifted = lift(&db(), vec![widget_bp("WBP_Panel", vec![], vec![], Some(held))]).unwrap();
    let panel = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(panel.contains("    widget Row: HorizontalBox slot(LayoutData: AnchorData(Offsets: Margin(Bottom: 720.0, Left: 0.0, Right: 720.0, Top: 0.0)))\n"), "{panel}");
    compiles(&[panel]);
    // One that sets nothing is the canvas loom makes, which an empty tree does not need.
    let plain = json!({"name": "CanvasPanel_0", "class": "/Script/UMG.CanvasPanel", "values": {}});
    let lifted = lift(&db(), vec![widget_bp("WBP_Panel", vec![], vec![], Some(plain))]).unwrap();
    assert!(!source_of(&lifted, "/Game/Shop/WBP_Panel").contains("widget "), "{}", source_of(&lifted, "/Game/Shop/WBP_Panel"));
}

#[test]
fn a_canvas_offset_the_cook_left_out_is_placed_at_the_slots_own() {
    // A cooked slot leaves out the offsets that are still the slot's, Left 0, Top 0, Right 100 and
    // Bottom 30, so a widget whose slot saves only where it is keeps the slot's size.
    let tree = json!({"name": "CanvasPanel_0", "class": "/Script/UMG.CanvasPanel", "values": {}, "slots": [
        {"class": "/Script/UMG.CanvasPanelSlot", "values": {"LayoutData": {"Offsets": {"Left": 600.0, "Top": 200.0}}}, "content": {"name": "Panel", "class": "/Script/UMG.HorizontalBox", "values": {}}},
        {"class": "/Script/UMG.CanvasPanelSlot", "values": {}, "content": {"name": "Row", "class": "/Script/UMG.HorizontalBox", "values": {}}}
    ]});
    let lifted = lift(&db(), vec![widget_bp("WBP_Panel", vec![], vec![], Some(tree))]).unwrap();
    let panel = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(panel.contains("widget Panel: HorizontalBox at 600 200 size 100 30\n"), "{panel}");
    assert!(panel.contains("widget Row: HorizontalBox at 0 0 size 100 30\n"), "{panel}");
    compiles(&[panel]);
}

#[test]
fn a_call_of_the_parents_event_in_its_handler_is_super() {
    // An event's handler that calls its parent's version, as Call to Parent Function does: a
    // final call of the parent's event itself.
    let entry = int_param("EntryPoint", "in");
    let graph_code = vec![computed_jump(0, &entry), at(10, call("/Script/Engine.Actor:ReceiveBeginPlay", vec![]))];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry], graph_code, 20);
    let begin_play = protected_event(function("ReceiveBeginPlay", vec![], vec![call_graph(10)], 15));
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![graph, begin_play]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("on ReceiveBeginPlay {\n    super.ReceiveBeginPlay()\n}\n"), "{shop}");
    let built = compile_together(&[shop]).unwrap_or_else(|e| panic!("{e}\n{shop}"));
    assert!(built[0].contains(r#""kind":"call_parent","function":"/Script/Engine.Actor:ReceiveBeginPlay""#), "{}", built[0]);
}

#[test]
fn a_call_of_the_parents_construction_script_in_its_override_is_super() {
    let code = vec![at(0, call("/Script/Engine.Actor:UserConstructionScript", vec![])), virtual_call(10, "K2_DestroyActor")];
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![overriding(event(function("UserConstructionScript", vec![], code, 20)))]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("on UserConstructionScript {\n    super.UserConstructionScript()\n    K2_DestroyActor()\n}\n"), "{shop}");
    compiles(&[shop]);
}

#[test]
fn an_engine_subsystem_got_from_its_class_is_subsystem() {
    // What a Get Engine Subsystem node compiles to: a pure call of GetEngineSubsystem with the
    // class.
    let class = "/Script/Engine.DataDrivenCVarEngineSubsystem";
    let found = prop("Found", object_ty(class));
    let get = call("/Script/Engine.SubsystemBlueprintLibrary:GetEngineSubsystem", vec![json!({"token": "Object", "path": class})]);
    let code = vec![let_(0, member("BP_Shop", found.clone()), get)];
    let bp = blueprint("BP_Shop", vec![found], json!({}), vec![function("Find", vec![], code, 20)]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("    Found = subsystem(DataDrivenCVarEngineSubsystem)\n"), "{shop}");
    compiles(&[shop]);
}

#[test]
fn a_class_made_a_string_through_its_soft_reference_is_string_of_the_class() {
    // What string() of a class compiles to: its soft reference made, then made a string, each
    // held in a temporary of its own.
    let ret = param("ReturnValue", t("string"), "return");
    let soft = prop("CallFunc_Conv_ClassToSoftClassReference_ReturnValue", json!({"kind": "soft_class", "meta": "/Script/CoreUObject.Object"}));
    let made = prop("CallFunc_Conv_SoftClassReferenceToString_ReturnValue", t("string"));
    let code = vec![
        let_(0, local(soft.clone()), call("/Script/Engine.KismetSystemLibrary:Conv_ClassToSoftClassReference", vec![json!({"token": "Object", "path": "/Script/Engine.Actor"})])),
        let_(10, local(made.clone()), call("/Script/Engine.KismetSystemLibrary:Conv_SoftClassReferenceToString", vec![local(soft.clone())])),
        let_(20, out_local(ret.clone()), local(made.clone())),
    ];
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![function("Where", vec![ret, soft, made], code, 30)]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("string(Actor)"), "{shop}");
    compiles(&[shop]);
}

#[test]
fn a_library_functions_call_passes_its_world_context_where_the_function_declares_it() {
    // BPL_Hits.Hit(amount, times, __WorldContext), as a library function compiles: the world
    // context the source doesn't give is declared last, and the call passes it there.
    let amount = int_param("amount", "in");
    let times = int_param("times", "in");
    let context = param("__WorldContext", object_ty("/Script/CoreUObject.Object"), "in");
    let ret = int_param("ReturnValue", "return");
    let mut hit = function("Hit", vec![amount.clone(), times, context, ret.clone()], vec![let_(0, out_local(ret), local(amount))], 10);
    hit["is_static"] = json!(true);
    let mut hits = blueprint("BPL_Hits", vec![], json!({}), vec![hit]);
    class_of(&mut hits).parent = "/Script/Engine.BlueprintFunctionLibrary".into();
    let total = int_prop("Total");
    let call = json!({"token": "Context", "object": {"token": "Object", "path": "/Game/Shop/BPL_Hits.Default__BPL_Hits_C"}, "member": {"token": "VirtualCall", "function": "Hit", "args": [int(3), int(2), self_()]}, "fail_silent": false});
    let shop = blueprint("BP_Shop", vec![total.clone()], json!({}), vec![function("Go", vec![], vec![let_(0, member("BP_Shop", total), call)], 10)]);
    let lifted = lift(&db(), vec![hits, shop]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("Total = BPL_Hits.Hit(3, 2)\n"), "{source}");
    compiles(&[source, source_of(&lifted, "/Game/Shop/BPL_Hits")]);
}

#[test]
fn a_parameters_default_is_in_the_signature_and_left_out_of_a_call_that_passes_it() {
    // BPL_Hits.Hit(amount: int, times: int = 2, bonus: float = 0.5): the producer gives each
    // input's default, and a call that leaves them out passes them.
    let amount = int_param("amount", "in");
    let mut times = int_param("times", "in");
    times["default"] = json!(2);
    let mut bonus = param("bonus", t("double"), "in");
    bonus["default"] = json!(0.5);
    let context = param("__WorldContext", object_ty("/Script/CoreUObject.Object"), "in");
    let ret = int_param("ReturnValue", "return");
    let mut hit = function("Hit", vec![amount.clone(), times, bonus, context, ret.clone()], vec![let_(0, out_local(ret), local(amount))], 10);
    hit["is_static"] = json!(true);
    let mut hits = blueprint("BPL_Hits", vec![], json!({}), vec![hit]);
    class_of(&mut hits).parent = "/Script/Engine.BlueprintFunctionLibrary".into();
    let call_hit = |args: Vec<Value>| json!({"token": "Context", "object": {"token": "Object", "path": "/Game/Shop/BPL_Hits.Default__BPL_Hits_C"}, "member": {"token": "VirtualCall", "function": "Hit", "args": args}, "fail_silent": false});
    let float = |v: f64| json!({"token": "Float", "value": v});
    let (left, given) = (int_prop("Left"), int_prop("Given"));
    let code = vec![
        let_(0, member("BP_Shop", left.clone()), call_hit(vec![int(3), int(2), float(0.5), self_()])),
        let_(10, member("BP_Shop", given.clone()), call_hit(vec![int(3), int(1), float(0.0), self_()])),
    ];
    let shop = blueprint("BP_Shop", vec![left, given], json!({}), vec![function("Go", vec![], code, 20)]);
    let lifted = lift(&db(), vec![hits, shop]).unwrap();
    let library = source_of(&lifted, "/Game/Shop/BPL_Hits");
    assert!(library.contains("fn Hit(amount: int, times: int = 2, bonus: float = 0.5) -> int {"), "{library}");
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("Left = BPL_Hits.Hit(3)\n"), "{source}");
    assert!(source.contains("Given = BPL_Hits.Hit(3, 1, 0.0)\n"), "{source}");
    compiles(&[source, library]);
}

/// BP_Shop with a pure function Next, whose code is `code`, returning ReturnValue.
fn pure_next(code: Vec<Value>, locals: Vec<Value>) -> Asset {
    let mut next = function("Next", locals, code, 20);
    next["pure"] = json!(true);
    blueprint("BP_Shop", vec![int_prop("Reads")], json!({}), vec![next])
}

#[test]
fn a_pure_function_that_sets_a_member_is_pure_mut() {
    // pure and pure mut compile alike; one that changes what is outside it was pure mut.
    let ret = int_param("ReturnValue", "return");
    let reads = int_prop("Reads");
    let code = vec![
        let_(0, member("BP_Shop", reads.clone()), math("Add_IntInt", vec![member("BP_Shop", reads.clone()), int(1)])),
        let_(10, out_local(ret.clone()), member("BP_Shop", reads)),
    ];
    let lifted = lift(&db(), vec![pure_next(code, vec![ret])]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("pure mut fn Next() -> int {"), "{shop}");
    compiles(&[shop]);
}

#[test]
fn a_pure_function_that_only_computes_is_pure() {
    let ret = int_param("ReturnValue", "return");
    let code = vec![let_(0, out_local(ret.clone()), math("Add_IntInt", vec![member("BP_Shop", int_prop("Reads")), int(1)]))];
    let lifted = lift(&db(), vec![pure_next(code, vec![ret])]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("\npure fn Next() -> int {"), "{shop}");
    compiles(&[shop]);
}

/// BP_Shop, whose Pick sets Got to what one of its soft references loads: `loads` called on
/// it, then cast back to the reference's class as load() does, with `cast`.
fn loading(reference: Value, got: Value, loads: &str, cast: &str) -> Asset {
    let loaded = prop("CallFunc_Load_ReturnValue", object_ty("/Script/CoreUObject.Object"));
    let code = vec![
        let_(0, local(loaded.clone()), call(&format!("/Script/Engine.KismetSystemLibrary:{loads}"), vec![member("BP_Shop", reference.clone())])),
        let_(10, member("BP_Shop", got.clone()), json!({"token": cast, "class": "/Script/Engine.Actor", "value": local(loaded.clone())})),
    ];
    blueprint("BP_Shop", vec![reference, got], json!({}), vec![function("Pick", vec![loaded], code, 20)])
}

#[test]
fn a_soft_class_loaded_and_cast_back_to_its_class_is_load() {
    let engine = prop("Engine", json!({"kind": "soft_class", "meta": "/Script/Engine.Actor"}));
    let picked = prop("Picked", json!({"kind": "class", "meta": "/Script/Engine.Actor"}));
    let lifted = lift(&db(), vec![loading(engine, picked, "LoadClassAsset_Blocking", "MetaCast")]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("Picked = load(Engine)\n"), "{shop}");
    compiles(&[shop]);
}

#[test]
fn a_soft_object_loaded_and_cast_back_to_its_class_is_load() {
    let thing = prop("Thing", json!({"kind": "soft_object", "class": "/Script/Engine.Actor"}));
    let found = prop("Found", object_ty("/Script/Engine.Actor"));
    let lifted = lift(&db(), vec![loading(thing, found, "LoadAsset_Blocking", "DynamicCast")]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("Found = load(Thing)\n"), "{shop}");
    compiles(&[shop]);
}

#[test]
fn a_soft_reference_checked_is_valid() {
    let thing = prop("Thing", json!({"kind": "soft_object", "class": "/Script/Engine.Actor"}));
    let ok = prop("Ok", t("bool"));
    let check = call("/Script/Engine.KismetSystemLibrary:IsValidSoftObjectReference", vec![member("BP_Shop", thing.clone())]);
    let code = vec![let_(0, member("BP_Shop", ok.clone()), check)];
    let bp = blueprint("BP_Shop", vec![thing, ok], json!({}), vec![function("Check", vec![], code, 10)]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("Ok = valid(Thing)\n"), "{shop}");
    compiles(&[shop]);
}

#[test]
fn a_widget_created_with_no_owning_player_is_create_widget() {
    let lifted = lift(&db(), panel_and_shop(json!({"token": "NoObject"}))).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("    Shown = create_widget(WBP_Panel)\n"), "{shop}");
    compiles(&[shop, source_of(&lifted, "/Game/Shop/WBP_Panel")]);
}

#[test]
fn a_widget_created_with_an_owning_player_is_create_widget_with_the_player() {
    let lifted = lift(&db(), panel_and_shop(member("BP_Shop", player_var()))).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("    Shown = create_widget(WBP_Panel, Player)\n"), "{shop}");
    compiles(&[shop, source_of(&lifted, "/Game/Shop/WBP_Panel")]);
}

#[test]
fn a_value_passed_by_reference_stays_a_variable_and_a_copy() {
    // The compiler copies a variable's value into a local and sorts that: the local is kept, and
    // declared with its type, so it is a copy and the sort leaves the variable alone.
    let names = prop("Names", array_ty(t("string")));
    let copy = prop("CallFunc_Names_Copy", array_ty(t("string")));
    let sort = at(10, call("/Script/Engine.KismetArrayLibrary:SortStringArray", vec![local(copy.clone()), boolean(false), byte(0)]));
    let code = vec![let_(0, local(copy.clone()), member("BP_Shop", names.clone())), sort];
    let bp = blueprint("BP_Shop", vec![names], json!({}), vec![function("Sorted", vec![copy], code, 20)]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains(": array<string> = Names\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_data_table_row_read_and_branched_on_is_get_row_and_an_enum_field_holds_its_values() {
    // What a Get Data Table Row node compiles to: the call into a bool and a row, then a branch
    // on the bool. The row's enum field is compared as a byte, and an enum variable set to one.
    let table = prop("Table", object_ty("/Script/Engine.DataTable"));
    let last = prop("Last", enum_ty("/Script/Test.ESide"));
    let key = param("Key", t("name"), "in");
    let found = prop("CallFunc_GetDataTableRowFromName_ReturnValue", t("bool"));
    let row = prop("CallFunc_GetDataTableRowFromName_OutRow", struct_ty("/Script/Test.Trait"));
    let same = prop("CallFunc_EqualEqual_ByteByte_ReturnValue", t("bool"));
    let read = call("/Script/Engine.DataTableFunctionLibrary:GetDataTableRowFromName", vec![member("BP_Shop", table.clone()), local(key.clone()), local(row.clone())]);
    let side = json!({"token": "StructMember", "variable": variable("/Script/Test.Trait", &prop("Side", enum_ty("/Script/Test.ESide"))), "value": local(row.clone())});
    let code = vec![
        let_(0, local(found.clone()), read),
        jump_if_not(10, local(found.clone()), 50),
        let_(20, local(same.clone()), math("EqualEqual_ByteByte", vec![side, byte(1)])),
        jump_if_not(30, local(same.clone()), 50),
        let_(40, member("BP_Shop", last.clone()), byte(1)),
    ];
    let look = function("Look", vec![key, found, row, same], code, 50);
    let bp = blueprint("BP_Shop", vec![table, last], json!({}), vec![look]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    if get_row(Table, Key, getDataTableRowFromNameOutRow) {\n"), "{source}");
    assert!(source.contains("if getDataTableRowFromNameOutRow.Side == ESide.Closed {\n"), "{source}");
    assert!(source.contains("Last = ESide.Closed\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn get_row_loom_built_as_a_value_is_read_back_as_one() {
    // Has(Key) returns `get_row(Table, Key, Row)`: the build sets a local of its own to whether
    // the row was found, true where it was and false where not, and returns it.
    let table = prop("Table", object_ty("/Script/Engine.DataTable"));
    let row = prop("Row", struct_ty("/Script/Test.Trait"));
    let key = param("Key", t("name"), "in");
    let ret = param("ReturnValue", t("bool"), "return");
    let read_ok = prop("CallFunc_GetDataTableRowFromName_ReturnValue", t("bool"));
    let read_row = prop("CallFunc_GetDataTableRowFromName_OutRow", struct_ty("/Script/Test.Trait"));
    let found = prop(&Local::Found.name(1), t("bool"));
    let read = call("/Script/Engine.DataTableFunctionLibrary:GetDataTableRowFromName", vec![member("BP_Shop", table.clone()), local(key.clone()), local(read_row.clone())]);
    let code = vec![
        let_(0, local(read_ok.clone()), read),
        jump_if_not(10, local(read_ok.clone()), 40),
        let_(20, member("BP_Shop", row.clone()), local(read_row.clone())),
        let_(25, local(found.clone()), boolean(true)),
        jump(30, 45),
        let_(40, local(found.clone()), boolean(false)),
        let_(45, out_local(ret.clone()), local(found.clone())),
    ];
    let has = function("Has", vec![key, ret, read_ok, read_row, found], code, 50);
    let bp = blueprint("BP_Shop", vec![table, row], json!({}), vec![has]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("let result = get_row(Table, Key, Row)\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_record_of_a_calls_outputs_that_nothing_reads_is_the_call_alone() {
    // Pair has two outputs, so a call keeps them in a record; nothing reads it.
    let first = int_param("First", "out");
    let second = int_param("Second", "out");
    let pair = function("Pair", vec![first, second], vec![], 0);
    let got_first = int_prop("CallFunc_Pair_First");
    let got_second = int_prop("CallFunc_Pair_Second");
    let go_call = at(0, call(&format!("{}:Pair", class("BP_Shop")), vec![local(got_first.clone()), local(got_second.clone())]));
    let go = function("Go", vec![got_first, got_second], vec![go_call], 10);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![pair, go]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("fn Go() {\n    Pair()\n}"), "{source}");
    compiles(&[source]);
}

#[test]
fn names_keep_their_spelling_in_backticks_where_they_need_them() {
    // A variable called if, a function with spaces in its name, and a parameter called in: each
    // is written as the asset has it, since other assets find them by those names.
    let reserved = int_prop("if");
    let amount = int_param("in", "in");
    let sum = int_prop("CallFunc_Add_IntInt_ReturnValue");
    let code = vec![
        let_(0, local(sum.clone()), math("Add_IntInt", vec![member("BP_Shop", reserved.clone()), local(amount.clone())])),
        let_(10, member("BP_Shop", reserved.clone()), local(sum.clone())),
    ];
    let scale = function("Scale Stock", vec![amount, sum], code, 20);
    let bp = blueprint("BP_Shop", vec![reserved], json!({"if": 3}), vec![scale]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var `if`: int = 3\n\n\
         fn `Scale Stock`(in: int) {\n    \
             `if` = `if` + in\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn a_name_no_source_can_write_fails_its_asset() {
    let odd = int_prop("a`b");
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![odd], json!({}), vec![])]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains("loom cannot express: the name \"a`b\""), "{err}");
    let refused = crate::lift::Refused::of(lifted[0].source.as_ref().unwrap_err()).expect("a refusal");
    assert_eq!(refused.kind, crate::lift::Refusal::Inexpressible);
}

/// A Select node's value: its index, then each option's number and value, then the default,
/// a local the compiler never sets.
fn select(index: Value, options: Vec<(Value, Value)>, default: Value) -> Value {
    let cases: Vec<Value> = options.into_iter().map(|(n, v)| json!([n, v])).collect();
    json!({"token": "Switch", "index": index, "cases": cases, "default": default})
}

#[test]
fn a_select_on_an_int_is_a_match() {
    let count = int_param("Count", "in");
    let ret = param("ReturnValue", t("string"), "return");
    let default = prop("K2Node_Select_Default", t("string"));
    let pick = select(local(count.clone()), vec![(int(0), string("none")), (int(1), string("one"))], local(default.clone()));
    let code = vec![let_(0, out_local(ret.clone()), pick)];
    let label = function("Label", vec![count, ret, default], code, 30);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![label]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         fn Label(Count: int) -> string {\n    \
             let selectDefault: string\n    \
             let result = match Count { 0 { \"none\" } 1 { \"one\" } else { selectDefault } }\n    \
             return result\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn a_select_on_a_bool_inside_an_or_is_chosen_before_it() {
    // A Select wired into an Or node is computed before it, and loom builds an if as a branch,
    // which || cannot hold, so the if is given a let of its own first.
    let open = param("Open", t("bool"), "in");
    let count = int_param("Count", "in");
    let flag = prop("Flag", t("bool"));
    let default = prop("K2Node_Select_Default", t("int"));
    let options = vec![(boolean(false), int(1)), (boolean(true), int(2))];
    let picked = select(local(open.clone()), options, local(default.clone()));
    let same = math("EqualEqual_IntInt", vec![local(count.clone()), picked]);
    let code = vec![let_(0, member("BP_Shop", flag.clone()), math("BooleanOR", vec![local(open.clone()), same]))];
    let check = function("Check", vec![open, count, default], code, 30);
    let bp = blueprint("BP_Shop", vec![flag], json!({}), vec![check]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    let selected = if Open { 2 } else { 1 }\n    Flag = Open || Count == selected\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_struct_constant_whose_map_is_empty_is_written_without_it() {
    // An unset struct pin's default holds its map field empty, which is the field's zero.
    let ret = param("ReturnValue", struct_ty("/Script/Test.Ledger"), "return");
    let value = json!({"token": "StructConst", "structure": "/Script/Test.Ledger", "fields": [{"token": "MapConst", "entries": []}, int(3)]});
    let code = vec![let_(0, out_local(ret.clone()), value)];
    let make = function("Make", vec![ret], code, 30);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![make]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("Ledger(Count: 3)"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_map_constant_in_a_struct_is_keyed_by_its_keys_type() {
    // A map's keys of an enum are written as its values, as its literal's default gives them.
    let ledger = prop("Ledger", struct_ty("/Script/Test.Ledger"));
    let value = json!({"token": "StructConst", "structure": "/Script/Test.Ledger", "fields": [{"token": "MapConst", "entries": [[byte(1), int(5)]]}, int(3)]});
    let code = vec![let_(0, member("BP_Shop", ledger.clone()), value)];
    let fill = function("Fill", vec![], code, 30);
    let bp = blueprint("BP_Shop", vec![ledger], json!({}), vec![fill]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    Ledger.Entries[ESide.Closed] = 5\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_select_on_a_bool_is_an_if() {
    let open = param("Open", t("bool"), "in");
    let ret = param("ReturnValue", t("string"), "return");
    let default = prop("K2Node_Select_Default", t("string"));
    let options = vec![(boolean(false), string("closed")), (boolean(true), string("open"))];
    let code = vec![let_(0, out_local(ret.clone()), select(local(open.clone()), options, local(default.clone())))];
    let sign = function("Sign", vec![open, ret, default], code, 30);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![sign]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         fn Sign(Open: bool) -> string {\n    \
             let result = if Open { \"open\" } else { \"closed\" }\n    \
             return result\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn an_enum_variable_set_from_an_int_is_the_enum_called_with_it() {
    // What E_Season(1) compiles to: the int made a byte, which the variable is set to, as an
    // unchecked Byte to Enum node gives it.
    let season = prop("Season", byte_enum_ty(&format!("{FOLDER}/E_Season.E_Season")));
    let made = prop("CallFunc_Conv_IntToByte_ReturnValue", t("byte"));
    let code = vec![let_(0, local(made.clone()), math("Conv_IntToByte", vec![int(1)])), let_(10, member("BP_Shop", season.clone()), local(made.clone()))];
    let bp = blueprint("BP_Shop", vec![season], json!({}), vec![function("Pick", vec![made], code, 20)]);
    let lifted = lift(&db(), vec![bp, season_enum()]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("    Season = E_Season(1)\n"), "{shop}");
    compiles(&[shop, source_of(&lifted, "/Game/Shop/E_Season")]);
}

#[test]
fn a_literal_byte_beside_an_enum_arrays_item_is_the_enums_value() {
    // What Seasons[0] == E_Season.NewEnumerator1 compiles to: the item compared, as a byte, with the
    // value written out through Make Literal Byte.
    let seasons = prop("Seasons", array_ty(byte_enum_ty(&format!("{FOLDER}/E_Season.E_Season"))));
    let same = prop("Same", t("bool"));
    let literal = prop("CallFunc_MakeLiteralByte_ReturnValue", t("byte"));
    let item = json!({"token": "ArrayGetByRef", "array": member("BP_Shop", seasons.clone()), "index": int(0)});
    let code = vec![
        let_(0, local(literal.clone()), call("/Script/Engine.KismetSystemLibrary:MakeLiteralByte", vec![byte(1)])),
        let_(10, member("BP_Shop", same.clone()), math("EqualEqual_ByteByte", vec![item, local(literal.clone())])),
    ];
    let bp = blueprint("BP_Shop", vec![seasons, same], json!({}), vec![function("Check", vec![literal], code, 20)]);
    let lifted = lift(&db(), vec![bp, season_enum()]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("    Same = Seasons[0] == E_Season.NewEnumerator1\n"), "{shop}");
    compiles(&[shop, source_of(&lifted, "/Game/Shop/E_Season")]);
}

#[test]
fn a_values_own_name_is_kept_with_its_label() {
    // A value a source made has its own name, and keeps a label it was given; one the editor
    // made, NewEnumerator0, is named by its label instead.
    let value = |name: &str, value: i64, label: Option<&str>| loom_cooked::EnumValue { name: name.to_string(), value, label: label.map(|l| loom_cooked::TextValue::Source(l.to_string())) };
    let tool = Asset::Enum(loom_cooked::Enum {
        path: format!("{FOLDER}/E_Tool"),
        values: vec![value("Hammer", 0, None), value("Saw", 1, Some("Hand Saw")), value("Chisel", 2, Some("Chisel"))],
    });
    let lifted = lift(&db(), vec![tool]).unwrap();
    assert_eq!(source_of(&lifted, "/Game/Shop/E_Tool"), "enum E_Tool at /Game/Shop/E_Tool {\n    Hammer\n    Saw \"Hand Saw\"\n    Chisel\n}\n");
}

#[test]
fn a_select_on_an_enum_matches_its_values() {
    let season = prop("Season", byte_enum_ty(&format!("{FOLDER}/E_Season.E_Season")));
    let ret = int_param("ReturnValue", "return");
    let default = int_prop("K2Node_Select_Default");
    let pick = select(member("BP_Shop", season.clone()), vec![(byte(0), int(12)), (byte(1), int(16))], local(default.clone()));
    let code = vec![let_(0, out_local(ret.clone()), pick)];
    let hours = function("Hours", vec![ret, default], code, 30);
    let bp = blueprint("BP_Shop", vec![season], json!({}), vec![hours]);

    let lifted = lift(&db(), vec![bp, season_enum()]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    let enumeration = source_of(&lifted, "/Game/Shop/E_Season");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Season: E_Season\n\n\
         fn Hours() -> int {\n    \
             let selectDefault: int\n    \
             let result = match Season { E_Season.NewEnumerator0 { 12 } E_Season.NewEnumerator1 { 16 } else { selectDefault } }\n    \
             return result\n\
         }\n"
    );
    compiles(&[source, enumeration]);
}

#[test]
fn a_select_on_a_byte_whose_enum_is_unknown_fails_its_asset() {
    let ret = int_param("ReturnValue", "return");
    let default = int_prop("K2Node_Select_Default");
    let index = math("Conv_IntToByte", vec![int(1)]);
    let code = vec![let_(0, out_local(ret.clone()), select(index, vec![(byte(0), int(12)), (byte(1), int(16))], local(default.clone())))];
    let hours = function("Hours", vec![ret, default], code, 30);
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![], json!({}), vec![hours])]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains("not lifted yet: a Select on a byte or on an enum not read from a variable"), "{err}");
}

#[test]
fn native_struct_defaults_lift_with_their_bytes_narrow_ints_and_fixed_size_arrays() {
    let cell = prop("Cell", struct_ty("/Script/Test.Cell"));
    let tint = prop("Tint", struct_ty("/Script/CoreUObject.Color"));
    let turn = prop("Turn", struct_ty("/Script/CoreUObject.Quat"));
    // A fixed-size field holds every item; a field at its zero is left out.
    let defaults = json!({
        "Cell": {"Flags": 3, "Sides": ["Open", "Closed", "Open", "Open"], "Cost": 0.00001},
        "Tint": {"B": 0, "G": 128, "R": 255, "A": 255},
        "Turn": {"X": 0.0, "Y": 0.0, "Z": 0.5, "W": 1.0},
    });
    let bp = blueprint("BP_Shop", vec![cell, tint, turn], defaults, vec![]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Cell: Cell = Cell(Cost: 0.00001, Flags: 3, Sides: [ESide.Open, ESide.Closed, ESide.Open, ESide.Open])\n\
         var Tint: Color = Color(A: 255, G: 128, R: 255)\n\
         var Turn: Quat = Quat(W: 1.0, Z: 0.5)\n"
    );
    compiles(&[source]);
}

#[test]
fn a_vector_or_a_rotator_written_out_is_made() {
    let returns = |ty: &str, value: Value| {
        let ret = param("ReturnValue", struct_ty(&format!("/Script/CoreUObject.{ty}")), "return");
        let code = vec![let_(0, out_local(ret.clone()), value)];
        function(&format!("Some{ty}"), vec![ret], code, 30)
    };
    let size = returns("Vector", json!({"token": "Vector", "x": 15.0, "y": 15.0, "z": 1.0}));
    let turn = returns("Rotator", json!({"token": "Rotator", "pitch": 0.0, "yaw": 90.0, "roll": 0.0}));
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![size, turn]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         fn SomeRotator() -> Rotator {\n    \
             let result = Rotator(Pitch: 0.0, Yaw: 90.0, Roll: 0.0)\n    \
             return result\n\
         }\n\n\
         fn SomeVector() -> Vector {\n    \
             let result = Vector(X: 15.0, Y: 15.0, Z: 1.0)\n    \
             return result\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn a_struct_local_the_original_never_starts_is_declared_with_no_value() {
    // Spot(Far) gives one of two places, through a local that each branch sets. The function's
    // locals start at their zeros, so the original sets none to its zero first, and Loom builds no
    // call to make one. Again starts it at its zero, which the build keeps.
    let spot = |name: &str, start: bool| {
        let far = param("Far", t("bool"), "in");
        let ret = param("ReturnValue", struct_ty("/Script/CoreUObject.Vector"), "return");
        let at = prop("At", struct_ty("/Script/CoreUObject.Vector"));
        let place = |x: f64| json!({"token": "Vector", "x": x, "y": 0.0, "z": 0.0});
        let mut code = vec![
            jump_if_not(10, local(far.clone()), 40),
            let_(20, local(at.clone()), place(1.0)),
            jump(30, 50),
            let_(40, local(at.clone()), place(2.0)),
            let_(50, out_local(ret.clone()), local(at.clone())),
        ];
        if start {
            code.insert(0, let_(0, local(at.clone()), place(0.0)));
        }
        function(name, vec![far, ret, at], code, 60)
    };
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![spot("Spot", false), spot("Again", true)]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("fn Spot(Far: bool) -> Vector {\n    let At: Vector\n"), "{source}");
    assert!(source.contains("fn Again(Far: bool) -> Vector {\n    let At: Vector = Vector("), "{source}");
    compiles(&[source]);
}

#[test]
fn a_key_is_written_by_its_name() {
    // A key on a pin, as a Blueprint compiles one: a constant with only its name, which
    // Blueprints can't set by the field.
    let key = |name: &str| json!({"token": "StructConst", "structure": "/Script/InputCore.Key", "fields": [{"token": "Name", "value": name}]});
    let hotkey = prop("Hotkey", struct_ty("/Script/InputCore.Key"));
    let set = function("Rebind", vec![], vec![let_(0, member("BP_Shop", hotkey.clone()), key("F8"))], 30);
    let bp = blueprint("BP_Shop", vec![hotkey], json!({"Hotkey": {"KeyName": "F9"}}), vec![set]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert_eq!(
        source,
        "blueprint BP_Shop : Actor at /Game/Shop/BP_Shop\n\n\
         var Hotkey: Key = \"F9\"\n\n\
         fn Rebind() {\n    \
             Hotkey = \"F8\"\n\
         }\n"
    );
    compiles(&[source]);
}

#[test]
fn another_objects_enum_is_compared_by_its_values_and_a_subclass_member_is_reached_by_a_cast() {
    // Agent's Side is compared with a byte, as an Equal node on an enum compiles. Then the
    // bytecode sets Agent's Side through an Actor, which the VM takes as an Agent.
    let side = prop("Side", enum_ty("/Script/Test.ESide"));
    let agent = param("Someone", object_ty("/Script/Test.Agent"), "in");
    let actor = param("Thing", object_ty("/Script/Engine.Actor"), "in");
    let same = prop("CallFunc_EqualEqual_ByteByte_ReturnValue", t("bool"));
    let side_of = |object: Value| json!({"token": "Context", "object": object, "member": {"token": "Instance", "variable": variable("/Script/Test.Agent", &side)}, "fail_silent": false});
    let code = vec![
        let_(0, local(same.clone()), math("EqualEqual_ByteByte", vec![side_of(local(agent.clone())), byte(1)])),
        jump_if_not(10, local(same.clone()), 30),
        let_(20, side_of(local(actor.clone())), byte(1)),
    ];
    let close = function("Close", vec![agent, actor, same], code, 30);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![close]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("if Someone.Side == ESide.Closed {\n"), "{source}");
    assert!(source.contains("cast(Thing, Agent).Side = ESide.Closed\n"), "{source}");
    compiles(&[source]);
}

/// A call of one of KismetNodeHelperLibrary's functions that read an enum's value, which take the
/// enum and the value.
fn of_enum(function: &str, value: Value) -> Value {
    call(&format!("/Script/Engine.KismetNodeHelperLibrary:{function}"), vec![json!({"token": "Object", "path": "/Script/Engine.ETickingGroup"}), value])
}

#[test]
fn an_enums_display_name_is_its_value_as_text_made_a_string() {
    // What an Enum to String node compiles to: a call given the enum and the value, which gives
    // the display name, as text() of the value does.
    let side = param("Side", enum_ty("/Script/Engine.ETickingGroup"), "in");
    let ret = param("ReturnValue", t("string"), "return");
    let code = vec![let_(0, out_local(ret.clone()), of_enum("GetEnumeratorUserFriendlyName", local(side.clone())))];
    let describe = function("Describe", vec![side, ret], code, 10);
    let lifted = lift(&crate::types::TypeDb::parse(crate::fixtures::engine()).unwrap(), vec![blueprint("BP_Shop", vec![], json!({}), vec![describe])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("let result = string(text(Side))\n"), "{source}");
}

#[test]
fn an_enums_display_name_made_text_is_text_of_the_value_and_its_name_is_name_of_it() {
    // What text() and name() of an enum compile to.
    let side = param("Side", enum_ty("/Script/Engine.ETickingGroup"), "in");
    let shown = param("Shown", t("text"), "out");
    let named = param("Named", t("name"), "out");
    let made_text = call("/Script/Engine.KismetTextLibrary:Conv_StringToText", vec![of_enum("GetEnumeratorUserFriendlyName", local(side.clone()))]);
    let code = vec![let_(0, out_local(shown.clone()), made_text), let_(1, out_local(named.clone()), of_enum("GetEnumeratorName", local(side.clone())))];
    let describe = function("Describe", vec![side, shown, named], code, 10);
    let lifted = lift(&crate::types::TypeDb::parse(crate::fixtures::engine()).unwrap(), vec![blueprint("BP_Shop", vec![], json!({}), vec![describe])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("Shown = text(Side)\n"), "{source}");
    assert!(source.contains("Named = name(Side)\n"), "{source}");
}

#[test]
fn a_bytes_conversion_given_an_enums_value_is_a_call_of_it_and_the_enums_own_is_the_conversion() {
    // The editor wires an enum's value straight to To String (Byte)'s pin, which gives its
    // number, where string() of it gives its name. To Integer (Byte) is int() of it either way.
    let side = param("Side", enum_ty("/Script/Engine.ETickingGroup"), "in");
    let number = param("Number", t("string"), "out");
    let count = param("Count", t("int"), "out");
    let code = vec![
        let_(0, out_local(number.clone()), call("/Script/Engine.KismetStringLibrary:Conv_ByteToString", vec![local(side.clone())])),
        let_(1, out_local(count.clone()), call("/Script/Engine.KismetMathLibrary:Conv_ByteToInt", vec![local(side.clone())])),
    ];
    let describe = function("Describe", vec![side, number, count], code, 10);
    let db = crate::types::TypeDb::parse(crate::fixtures::engine()).unwrap();
    let lifted = lift(&db, vec![blueprint("BP_Shop", vec![], json!({}), vec![describe])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("Number = KismetStringLibrary.Conv_ByteToString(Side)\n"), "{source}");
    assert!(source.contains("Count = int(Side)\n"), "{source}");
    crate::lower::lower(&crate::syntax::parse(&source).unwrap(), "test.lm", &db).unwrap_or_else(|e| panic!("{e}\n{source}"));
}

#[test]
fn an_object_written_as_a_string_is_its_path() {
    // An object's value is its full path.
    let target = editable(prop("Target", object_ty("/Script/Engine.Actor")));
    let defaults = json!({"Target": "/Game/Shop/Stall.Stall"});
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![target], defaults, vec![])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("editable var Target: Actor = /Game/Shop/Stall.Stall\n"), "{source}");
}

#[test]
fn a_quaternion_turns_into_the_rotator_the_engine_gives() {
    // A quarter turn about each axis in turn: yaw about Z, pitch about Y, roll about X.
    let half = std::f64::consts::FRAC_1_SQRT_2;
    let close = |(p, y, r): (f64, f64, f64), want: (f64, f64, f64)| (p - want.0).abs() < 1e-9 && (y - want.1).abs() < 1e-9 && (r - want.2).abs() < 1e-9;
    assert!(close(super::bytecode::rotator_of(0.0, 0.0, half, half), (0.0, 90.0, 0.0)));
    assert!(close(super::bytecode::rotator_of(half, 0.0, 0.0, half), (0.0, 0.0, -90.0)));
    assert!(close(super::bytecode::rotator_of(0.0, 0.0, 0.0, 1.0), (0.0, 0.0, 0.0)));
}

/// A transform constant moved by `translation`, unrotated and unscaled.
fn transform(translation: [f64; 3]) -> Value {
    json!({"token": "Transform", "rotation": [0.0, -0.0, 0.0, 1.0], "translation": translation, "scale": [1.0, 1.0, 1.0]})
}

#[test]
fn a_transform_constant_is_written_as_the_struct() {
    let db = crate::types::TypeDb::parse(crate::fixtures::engine()).unwrap();
    let place = prop("Place", struct_ty("/Script/CoreUObject.Transform"));
    let code = vec![let_(0, member("BP_Shop", place.clone()), transform([5.0, 0.0, 0.0]))];
    let reset = function("Reset", vec![], code, 10);
    let lifted = lift(&db, vec![blueprint("BP_Shop", vec![place], json!({}), vec![reset])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    Place = Transform(Location: Vector(X: 5.0, Y: 0.0, Z: 0.0), Rotation: Rotator(Pitch: 0.0, Yaw: 0.0, Roll: 0.0))\n"), "{source}");
    crate::lower::lower(&crate::syntax::parse(&source).unwrap(), "test.lm", &db).unwrap_or_else(|e| panic!("{e}\n{source}"));
}

#[test]
fn an_add_component_node_is_add_component_with_its_template() {
    let db = crate::types::TypeDb::parse(crate::fixtures::engine()).unwrap();
    let place = transform([0.0, 0.0, 10.0]);
    let add = |offset: usize, template: &str, manual: bool| {
        at(offset, call("/Script/Engine.Actor:AddComponent", vec![json!({"token": "Name", "value": template}), boolean(manual), place.clone(), self_(), boolean(false)]))
    };
    let grow = function("Grow", vec![], vec![add(0, "NODE_AddSceneComponent-1", false), add(10, "NODE_AddSceneComponent-2", true)], 20);
    let mut bp = blueprint("BP_Shop", vec![], json!({}), vec![grow]);
    let template = |name: &str, set: Value| loom_cooked::Component { subobjects: Default::default(), parent: None, name: name.into(), class: "/Script/Engine.SceneComponent".into(), values: values(set) };
    class_of(&mut bp).component_templates.push(template("NODE_AddSceneComponent-1", json!({"ComponentTags": ["grown"]})));
    class_of(&mut bp).component_templates.push(template("NODE_AddSceneComponent-2", json!({})));
    let lifted = lift(&db, vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    let place = "Transform(Location: Vector(X: 0.0, Y: 0.0, Z: 10.0), Rotation: Rotator(Pitch: 0.0, Yaw: 0.0, Roll: 0.0))";
    assert!(source.contains(&format!("    add_component(SceneComponent(ComponentTags: [\"grown\"]), {place})\n    add_component(SceneComponent, {place}, true)\n")), "{source}");
    crate::lower::lower(&crate::syntax::parse(&source).unwrap(), "test.lm", &db).unwrap_or_else(|e| panic!("{e}\n{source}"));
}


#[test]
fn a_niagara_components_user_parameters_are_lifted_as_the_fields_of_its_system() {
    let mut bp = blueprint("BP_Shop", vec![], json!({}), vec![]);
    let overrides = json!([
        {"name": "User.Tint", "type": "/Script/CoreUObject.LinearColor", "value": {"R": 1.0, "G": 0.25, "B": 0.0, "A": 1.0}},
        {"name": "User.Rate", "type": "/Script/Niagara.NiagaraFloat", "value": 0.0},
        {"name": "User.On", "type": "/Script/Niagara.NiagaraBool", "value": true},
        {"name": "User.Offset", "type": "/Script/CoreUObject.Vector3f", "value": {"X": 1.0, "Y": -2.0, "Z": 0.5}},
        {"name": "User.Mesh", "type": "/Script/CoreUObject.Object", "value": null},
    ]);
    let set = values(json!({"Asset": "/Game/FX/NS_Sparks.NS_Sparks", "TemplateParameterOverrides": overrides}));
    class_of(&mut bp).components = vec![loom_cooked::Component { subobjects: Default::default(), parent: None, name: "Fx".into(), class: "/Script/Niagara.NiagaraComponent".into(), values: set }];
    let lifted = lift(&db(), vec![bp.clone()]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(
        source.contains("TemplateParameterOverrides: NS_Sparks(Tint: LinearColor(A: 1.0, G: 0.25, R: 1.0), Rate: 0.0, On: true, Offset: Vector(X: 1.0, Y: -2.0, Z: 0.5), Mesh: none)"),
        "{source}"
    );
    compiles(&[source]);

    // A data interface is an object of the component's own, written as its class with the fields
    // it sets, and given as the class's path with those fields.
    let mut curve = bp.clone();
    let owned = json!({"class": "/Script/Niagara.NiagaraDataInterfaceCurve", "values": {"bUseLUT": true}});
    class_of(&mut curve).components[0].values.insert(
        "TemplateParameterOverrides".into(),
        json!([{"name": "User.Curve", "type": "/Script/Niagara.NiagaraDataInterfaceCurve", "value": owned}]),
    );
    let lifted = lift(&db(), vec![curve]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("TemplateParameterOverrides: NS_Sparks(Curve: NiagaraDataInterfaceCurve(bUseLUT: true))"), "{source}");
    let built = compile_together(&[source]).unwrap_or_else(|e| panic!("{e}\n{source}"));
    assert!(built[0].contains(r#"{"name":"Curve","value":"/Script/Niagara.NiagaraDataInterfaceCurve","fields":[{"name":"bUseLUT""#), "{}", built[0]);

    // One given only by its object's path, as an older producer wrote it, cannot be written.
    let mut path = bp;
    class_of(&mut path).components[0].values.insert(
        "TemplateParameterOverrides".into(),
        json!([{"name": "User.Curve", "type": "/Script/Niagara.NiagaraDataInterfaceCurve", "value": "/Game/Shop/BP_Shop.BP_Shop_C:Fx_GEN_VARIABLE.NiagaraDataInterfaceCurve_0"}]),
    );
    let lifted = lift(&db(), vec![path]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains("a data interface parameter given as"), "{err}");
}

#[test]
fn a_niagara_components_user_parameters_lift_whatever_the_types_hold_of_its_system() {
    // The system is not in the types, and the types are as a plugin saved them before it wrote a
    // Niagara component's overrides as fields of its system: the map the engine declares.
    let old = crate::fixtures::SMALL
        .replace(r#""TemplateParameterOverrides": {"type": "fields:Asset""#, r#""TemplateParameterOverrides": {"type": "map<struct:/Script/Niagara.NiagaraVariableBase,struct:/Script/Niagara.NiagaraVariant>""#);
    assert_ne!(old, crate::fixtures::SMALL);
    let mut bp = blueprint("BP_Shop", vec![], json!({}), vec![]);
    let set = values(json!({
        "Asset": "/Game/FX/NS_Lights.NS_Lights",
        "TemplateParameterOverrides": [{"name": "User.FairyColor", "type": "/Script/CoreUObject.LinearColor", "value": {"R": 1.0, "G": 0.25, "B": 0.0, "A": 1.0}}],
    }));
    class_of(&mut bp).components = vec![loom_cooked::Component { subobjects: Default::default(), parent: None, name: "Fx".into(), class: "/Script/Niagara.NiagaraComponent".into(), values: set }];
    for types in [old.as_str(), crate::fixtures::SMALL] {
        let db = crate::types::TypeDb::parse(types).unwrap();
        let lifted = lift(&db, vec![bp.clone()]).unwrap();
        let source = source_of(&lifted, "/Game/Shop/BP_Shop");
        assert!(source.contains("TemplateParameterOverrides: NS_Lights(FairyColor: LinearColor(A: 1.0, G: 0.25, R: 1.0))"), "{source}");
        // Checking it is what refuses it, naming the system, until a build has loaded it.
        let err = compile_together(&[source]).unwrap_err().to_string();
        assert!(err.contains("no fields of /Game/FX/NS_Lights.NS_Lights"), "{err}");
    }
}

#[test]
fn an_add_component_node_wired_to_another_actor_adds_the_component_to_it() {
    let db = crate::types::TypeDb::parse(crate::fixtures::engine()).unwrap();
    let place = transform([0.0, 0.0, 0.0]);
    let other = prop("Other", object_ty("/Script/Engine.Actor"));
    let add = call("/Script/Engine.Actor:AddComponent", vec![json!({"token": "Name", "value": "NODE_AddSceneComponent-4"}), boolean(false), place, self_(), boolean(false)]);
    let code = vec![at(0, json!({"token": "Context", "object": member("BP_Shop", other.clone()), "member": add, "fail_silent": false}))];
    let mut bp = blueprint("BP_Shop", vec![other], json!({}), vec![function("Dress", vec![], code, 20)]);
    class_of(&mut bp).component_templates.push(loom_cooked::Component { subobjects: Default::default(), parent: None, name: "NODE_AddSceneComponent-4".into(), class: "/Script/Engine.SceneComponent".into(), values: values(json!({})) });
    let lifted = lift(&db, vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    Other.add_component(SceneComponent, Transform("), "{source}");
    let built = compile_together(&[source]).unwrap_or_else(|e| panic!("{e}\n{source}"));
    // The actor is fed to the node's target.
    assert!(built[0].contains(r#""from":"Dress/get4.Other","to":"Dress/add5.self""#), "{}", built[0]);
}

#[test]
fn a_widget_writes_a_value_it_saves_at_its_zero() {
    // A cook saves only what differs from the archetype, so a button's IsFocusable false, its
    // RenderOpacity 0 and its pivot's X at 0 are set, not left out.
    let tree = json!({"name": "Go", "class": "/Script/UMG.Button", "values": {"IsFocusable": false, "RenderOpacity": 0.0, "RenderTransformPivot": {"X": 0.0, "Y": 1.0}}});
    let db = crate::types::TypeDb::parse(crate::fixtures::engine()).unwrap();
    let lifted = lift(&db, vec![widget_bp("WBP_Panel", vec![], vec![], Some(tree))]).unwrap();
    let panel = source_of(&lifted, "/Game/Shop/WBP_Panel");
    for set in ["IsFocusable: false", "RenderOpacity: 0.0", "X: 0.0, Y: 1.0"] {
        assert!(panel.contains(set), "{set}: {panel}");
    }
    crate::lower::lower(&crate::syntax::parse(&panel).unwrap(), "test.lm", &db).unwrap_or_else(|e| panic!("{e}\n{panel}"));
}

#[test]
fn an_empty_tick_of_a_native_parent_is_left_out_and_one_with_code_is_kept() {
    let entry = int_param("EntryPoint", "in");
    let delta = param("DeltaSeconds", t("float"), "in");
    let ticks = int_prop("Ticks");
    let graph_code = vec![computed_jump(0, &entry), at(10, json!({"token": "PopExecutionFlow"})), let_(20, member("BP_Shop", ticks.clone()), int(1))];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry], graph_code, 40);
    let tick = |entry: i64| event(function("ReceiveTick", vec![delta.clone()], vec![call_graph(entry)], 15));
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![ticks.clone()], json!({}), vec![graph.clone(), tick(10)])]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(!shop.contains("ReceiveTick"), "{shop}");
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![ticks], json!({}), vec![graph, tick(20)])]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("on ReceiveTick(DeltaSeconds: float32) {\n    Ticks = 1\n"), "{shop}");
}

#[test]
fn a_local_set_to_casts_to_two_classes_is_declared_with_its_own_type() {
    // One local of an object type, set to a Controller and later to any actor: declared from its
    // first value it would be a Controller, which an actor need not be.
    let held = prop("Held", object_ty("/Script/Engine.Actor"));
    let seen = prop("Seen", object_ty("/Script/Engine.Actor"));
    let cast = |class: &str| json!({"token": "DynamicCast", "class": class, "value": member("BP_Shop", seen.clone())});
    let code = vec![let_(0, local(held.clone()), cast("/Script/Engine.Controller")), let_(10, member("BP_Shop", seen.clone()), local(held.clone())), let_(20, local(held.clone()), cast("/Script/Engine.Actor")), let_(30, member("BP_Shop", seen.clone()), local(held.clone()))];
    let bp = blueprint("BP_Shop", vec![seen], json!({}), vec![function("Look", vec![held], code, 40)]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    let Held: Actor = cast(Seen, "), "{source}");
}

#[test]
fn a_localized_text_keeps_its_namespace_and_key_and_a_string_tables_its_table() {
    let ret = param("ReturnValue", t("text"), "return");
    let localized = json!({"token": "Text", "value": {"source": "Hi", "key": "Greet", "namespace": "Menu"}});
    let code = vec![let_(0, out_local(ret.clone()), localized)];
    let greet = function("Greet", vec![ret], code, 10);
    let defaults = json!({
        "Title": {"table": "/Game/UI/ST_Menu.ST_Menu", "key": "Title"},
        "Plain": "Hello",
        "Keyed": {"source": "Bye", "key": "Bye"},
    });
    let vars = vec![prop("Title", t("text")), prop("Plain", t("text")), prop("Keyed", t("text"))];
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vars, defaults, vec![greet])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("var Title: text = loctable(\"/Game/UI/ST_Menu.ST_Menu\", \"Title\")\n"), "{source}");
    assert!(source.contains("var Plain: text = \"Hello\"\n"), "{source}");
    // A key with no namespace is in the empty one.
    assert!(source.contains("var Keyed: text = nsloctext(\"\", \"Bye\", \"Bye\")\n"), "{source}");
    assert!(source.contains("let result = nsloctext(\"Menu\", \"Greet\", \"Hi\")\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn an_input_key_event_is_its_nodes_handler_with_what_its_binding_sets() {
    let copied = int_prop("Copied");
    let entry = int_param("EntryPoint", "in");
    let graph_code = vec![
        computed_jump(0, &entry),
        let_(10, member("BP_Shop", copied.clone()), int(1)),
        json!({"at": 20, "token": "Return"}),
        let_(30, member("BP_Shop", copied.clone()), int(0)),
    ];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry], graph_code, 40);
    let key = param("Key", struct_ty("/Script/InputCore.Key"), "in");
    let pressed = event(function("InpActEvt_Ctrl_V_K2Node_InputKeyEvent_0", vec![key.clone()], vec![call_graph(10)], 15));
    let released = event(function("InpActEvt_F8_K2Node_InputKeyEvent_1", vec![key], vec![call_graph(30)], 15));
    let mut bp = blueprint("BP_Shop", vec![copied], json!({}), vec![graph, pressed, released]);
    let chord = |key: &str, ctrl: bool| json!({"Key": {"KeyName": key}, "bShift": false, "bCtrl": ctrl, "bAlt": false, "bCmd": false});
    class_of(&mut bp).dynamic_bindings = vec![loom_cooked::DynamicBinding {
        class: "/Script/Engine.InputKeyDelegateBinding".into(),
        values: values(json!({"InputKeyDelegateBindings": [
            {"InputChord": chord("V", true), "InputKeyEvent": "IE_Pressed", "FunctionNameToBind": "InpActEvt_Ctrl_V_K2Node_InputKeyEvent_0",
             "bConsumeInput": true, "bExecuteWhenPaused": false, "bOverrideParentBinding": true},
            {"InputChord": chord("F8", false), "InputKeyEvent": "IE_Released", "FunctionNameToBind": "InpActEvt_F8_K2Node_InputKeyEvent_1",
             "bConsumeInput": false, "bExecuteWhenPaused": true, "bOverrideParentBinding": true},
        ]})),
    }];

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("on InputKey(InputKey: \"V\", bControl: true).Pressed(Key: Key) {\n    Copied = 1\n}\n"), "{source}");
    assert!(source.contains("on InputKey(InputKey: \"F8\", bConsumeInput: false, bExecuteWhenPaused: true).Released(Key: Key) {\n    Copied = 0\n}\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn event_stubs_with_editor_tracepoints_lift() {
    // Blueprints compiled in the interactive editor emit EX_Tracepoint / EX_WireTracepoint
    // (serialized as Nothing) before and between the stub's parameter copies and ubergraph call.
    let copied = int_prop("Copied");
    let entry = int_param("EntryPoint", "in");
    let held = int_prop("K2Node_CustomEvent_Amount");
    let graph_code = vec![
        computed_jump(0, &entry),
        json!({"at": 10, "token": "Nothing"}),
        let_(11, member("BP_Shop", copied.clone()), local(held.clone())),
    ];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry, held.clone()], graph_code, 30);
    let amount = int_param("Amount", "in");
    let copy = json!({
        "at": 3,
        "token": "LetOnPersistentFrame",
        "variable": variable(&format!("{}:ExecuteUbergraph_BP_Shop", class("BP_Shop")), &held),
        "value": local(amount.clone()),
    });
    let stub_code = vec![
        json!({"at": 0, "token": "Nothing"}),
        json!({"at": 1, "token": "Nothing"}),
        copy,
        json!({"at": 21, "token": "Nothing"}),
        at(23, call(&format!("{}:ExecuteUbergraph_BP_Shop", class("BP_Shop")), vec![int(10)])),
    ];
    let custom = function("AddStock", vec![amount], stub_code, 38);
    let bp = blueprint("BP_Shop", vec![copied], json!({}), vec![graph, custom]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("event AddStock(Amount: int) {\n    Copied = Amount\n}\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn an_object_passed_where_an_unrelated_class_is_taken_is_refused_naming_both() {
    // The VM passes an object as it is, so a cooked call may give a parameter an object of a class
    // that neither derives from nor is a base of the parameter's.
    let taken = param("Someone", object_ty("/Script/Test.Agent"), "in");
    let take = function("Take", vec![taken], vec![], 10);
    let given = param("Part", object_ty("/Script/Engine.ActorComponent"), "in");
    let code = vec![at(0, call(&format!("{}:Take", class("BP_Shop")), vec![local(given.clone())]))];
    let give = function("Give", vec![given], code, 10);
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![], json!({}), vec![take, give])]).unwrap();
    let err = format!("{:#}", lifted[0].source.as_ref().unwrap_err());
    assert!(err.contains("an object of /Script/Engine.ActorComponent passed where /Script/Test.Agent is taken"), "{err}");
    let refused = crate::lift::Refused::of(lifted[0].source.as_ref().unwrap_err()).expect("a refusal");
    assert_eq!(refused.kind, crate::lift::Refusal::Inexpressible);
}

#[test]
fn a_mods_copy_of_a_class_passed_where_the_games_is_taken_names_the_copy() {
    // A mod ships its own copy of the game's Ctl, and passes it where the game's function takes
    // the game's own, as only its project, which made the game's assets take the copy, compiled.
    let game = blueprint("Ctl", vec![], json!({}), vec![]);
    let mut copy = blueprint("Ctl", vec![], json!({}), vec![]);
    class_of(&mut copy).path = "/Game/Mods/Copy/Ctl".into();
    let taken = param("Control", object_ty(&class("Ctl")), "in");
    let take = function("Take", vec![taken], vec![], 10);
    let given = param("Mine", object_ty("/Game/Mods/Copy/Ctl.Ctl_C"), "in");
    let code = vec![at(0, call(&format!("{}:Take", class("BP_Shop")), vec![local(given.clone())]))];
    let give = function("Give", vec![given], code, 10);
    let lifted = lift(&db(), vec![game, copy, blueprint("BP_Shop", vec![], json!({}), vec![take, give])]).unwrap();
    let shop = lifted.iter().find(|l| l.path == "/Game/Shop/BP_Shop").unwrap();
    let err = format!("{:#}", shop.source.as_ref().unwrap_err());
    assert!(err.contains("/Game/Mods/Copy/Ctl.Ctl_C, the mod's own class of the name of the game's /Game/Shop/Ctl.Ctl_C"), "{err}");
    let refused = crate::lift::Refused::of(shop.source.as_ref().unwrap_err()).expect("a refusal");
    assert_eq!(refused.kind, crate::lift::Refusal::Missing);
}

#[test]
fn a_set_written_out_holds_its_enums_values() {
    // A Make Set node of an enum fills its set with bytes, which are the enum's values.
    let sides = prop("Sides", json!({"kind": "set", "item": enum_ty("/Script/Test.ESide")}));
    let code = vec![at(0, json!({"token": "SetSet", "set": member("BP_Shop", sides.clone()), "items": [byte(1)]}))];
    let fill = function("Fill", vec![], code, 10);
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![sides], json!({}), vec![fill])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("[ESide.Closed]"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_set_members_nodes_implicit_cast_is_the_value_it_converts() {
    // The compiler converts a double given to a float field into a local of its own just before
    // the node, which a rebuild makes again from the value the source writes.
    let speed = prop("Speed", t("double"));
    let cast = prop("K2Node_SetFieldsInStruct_Size_ImplicitCast_1", t("float"));
    let ret = param("ReturnValue", t("float"), "return");
    let code = vec![
        let_(0, local(cast.clone()), json!({"token": "Cast", "conversion": "double_to_float", "value": member("BP_Shop", speed.clone())})),
        let_(10, out_local(ret.clone()), local(cast.clone())),
    ];
    let read = function("Read", vec![cast, ret], code, 20);
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![speed], json!({}), vec![read])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(!source.contains("ImplicitCast"), "{source}");
    assert!(source.contains(" = Speed\n"), "{source}");
}

#[test]
fn a_member_is_spelled_as_its_class_spells_it() {
    // The engine compares names without case, so a cook may name the game's Context `context`.
    let variable: loom_cooked::Variable = serde_json::from_value(json!({"owner": "/Script/Test.Agent", "name": "side", "property": {"name": "Side", "type": {"kind": "int"}}})).unwrap();
    assert_eq!(super::bytecode::member_name(&variable), "Side");
    let same: loom_cooked::Variable = serde_json::from_value(json!({"owner": "/Script/Test.Agent", "name": "Side"})).unwrap();
    assert_eq!(super::bytecode::member_name(&same), "Side");
}

#[test]
fn an_inputs_blueprint_of_a_name_the_projects_types_hold_too_is_named_by_path() {
    // A mod's widget may share its name with the game's, which a bare name would not tell apart.
    let pal = prop("Pal", object_ty(&class("Agent")));
    let agent = blueprint("Agent", vec![], json!({}), vec![]);
    let shop = blueprint("BP_Shop", vec![pal], json!({}), vec![]);
    let lifted = lift(&db(), vec![agent, shop]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("var Pal: /Game/Shop/Agent.Agent_C\n"), "{source}");
}

#[test]
fn a_graph_drawn_from_bytecode_has_its_events_as_entries_and_a_node_per_temporary() {
    // ReceiveBeginPlay enters the event graph, which sets Rate and Speed from one Sin node: the
    // compiler sets the node's temporary again before each set that reads it.
    let rate = prop("Rate", t("double"));
    let speed = prop("Speed", t("double"));
    let entry = int_param("EntryPoint", "in");
    let held = prop("CallFunc_Sin_ReturnValue", t("double"));
    let sin = || math("Sin", vec![member("BP_Shop", rate.clone())]);
    let graph_code = vec![
        computed_jump(0, &entry),
        let_(10, local(held.clone()), sin()),
        let_(20, member("BP_Shop", rate.clone()), local(held.clone())),
        let_(30, local(held.clone()), sin()),
        let_(40, member("BP_Shop", speed.clone()), local(held.clone())),
    ];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry, held], graph_code, 50);
    let begin_play = protected_event(function("ReceiveBeginPlay", vec![], vec![call_graph(10)], 15));
    let bp = blueprint("BP_Shop", vec![rate, speed], json!({}), vec![graph, begin_play]);

    let drawn = super::graphs(&db(), vec![bp]).unwrap();
    let ops = drawn.into_iter().next().unwrap().1.unwrap().ops;
    use crate::ops::{NodeKind, Op};
    let nodes: Vec<&NodeKind> = ops.iter().filter_map(|op| match op {
        Op::Node { graph, kind, .. } if graph == "EventGraph" => Some(kind),
        _ => None,
    }).collect();
    assert!(matches!(nodes[0], NodeKind::Event { event, .. } if event == "ReceiveBeginPlay"), "{nodes:?}");
    let sins = nodes.iter().filter(|k| matches!(k, NodeKind::Call { function } if function.ends_with(":Sin"))).count();
    assert_eq!(sins, 1, "one Sin node however often it is read: {nodes:?}");
    let sets = nodes.iter().filter(|k| matches!(k, NodeKind::Set { .. })).count();
    assert_eq!(sets, 2, "{nodes:?}");
    assert!(!ops.iter().any(|op| matches!(op, Op::Function { .. })), "no functions of loom's own: {ops:?}");
    let linked = |from: &str, to: &str| ops.iter().any(|op| matches!(op, Op::Link { from: f, to: t } if f.to_string() == from && t.to_string() == to));
    assert!(linked("EventGraph/event1.then", "EventGraph/set2.execute"), "{ops:?}");
    assert!(linked("EventGraph/set2.then", "EventGraph/set5.execute"), "{ops:?}");
    assert!(linked("EventGraph/call3.ReturnValue", "EventGraph/set5.Speed"), "{ops:?}");
}

#[test]
fn a_widgets_animation_is_its_movie_scene_and_the_tracks_of_its_widgets() {
    let tree = json!({"name": "warning", "class": "/Script/UMG.Image", "values": {}});
    let vars = vec![prop("warning", object_ty("/Script/UMG.Image")), prop("warning_blink", object_ty("/Script/UMG.WidgetAnimation"))];
    let mut panel = widget_bp("WBP_Panel", vars, vec![], Some(tree));
    let key = |value: f64| json!({"Value": value, "InterpMode": "RCIM_Cubic"});
    class_of(&mut panel).animations = vec![serde_json::from_value(json!({
        "name": "warning_blink",
        "values": {"PlaybackRange": "Inclusive:0:Exclusive:120001", "DisplayRate": {"Numerator": 20, "Denominator": 1}},
        "bindings": [{"widget": "warning", "tracks": [{
            "class": "/Script/MovieSceneTracks.MovieSceneFloatTrack",
            "values": {"PropertyBinding": {"PropertyName": "RenderOpacity", "PropertyPath": "RenderOpacity"}},
            "sections": [{"class": "/Script/MovieSceneTracks.MovieSceneFloatSection", "values": {
                "SectionRange": "Inclusive:0:Inclusive:120000",
                "FloatCurve": {"Times": [{"Value": 0}, {"Value": 60000}], "Values": [key(1.0), key(0.0)]},
            }}],
        }]}],
    }))
    .unwrap()];
    let db = crate::types::TypeDb::parse(crate::fixtures::engine()).unwrap();
    let lifted = lift(&db, vec![panel]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(!source.contains("var warning_blink"), "the widget compiler makes the animation's variable: {source}");
    assert!(source.contains("animation warning_blink(DisplayRate: FrameRate(Denominator: 1, Numerator: 20), PlaybackRange: \"Inclusive:0:Exclusive:120001\") {\n"), "{source}");
    assert!(source.contains("    track warning: MovieSceneFloatTrack(PropertyBinding: MovieScenePropertyBinding(PropertyName: \"RenderOpacity\", PropertyPath: \"RenderOpacity\")) {\n"), "{source}");
    assert!(source.contains("        section MovieSceneFloatSection(FloatCurve: MovieSceneFloatChannel(Times: [FrameNumber(Value: 0), FrameNumber(Value: 60000)]"), "{source}");
    crate::lower::lower(&crate::syntax::parse(&source).unwrap(), "test.lm", &db).unwrap();
}

#[test]
fn a_structs_make_function_is_the_struct_written_out() {
    // Loom builds a struct written out, as Transform(Location: Vector(..), ..), as its make
    // function, which comes back as the struct, each argument by its parameter's name.
    let db = crate::types::TypeDb::parse(crate::fixtures::engine()).unwrap();
    let place = prop("Place", struct_ty("/Script/CoreUObject.Transform"));
    let f = |n: f64| json!({"token": "Float", "value": n});
    let vec3 = |a: f64, b: f64, c: f64| math("MakeVector", vec![f(a), f(b), f(c)]);
    let make = math("MakeTransform", vec![vec3(0.0, 0.0, 10.0), math("MakeRotator", vec![f(0.0), f(0.0), f(0.0)]), json!({"token": "Vector", "x": 1.0, "y": 1.0, "z": 1.0})]);
    let code = vec![let_(0, member("BP_Shop", place.clone()), make)];
    let lifted = lift(&db, vec![blueprint("BP_Shop", vec![place], json!({}), vec![function("Reset", vec![], code, 10)])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(
        source.contains("Place = Transform(Location: Vector(X: 0.0, Y: 0.0, Z: 10.0), Rotation: Rotator(Roll: 0.0, Pitch: 0.0, Yaw: 0.0), Scale: Vector(X: 1.0, Y: 1.0, Z: 1.0))"),
        "{source}"
    );
    crate::lower::lower(&crate::syntax::parse(&source).unwrap(), "test.lm", &db).unwrap_or_else(|e| panic!("{e}\n{source}"));
}

#[test]
fn an_interface_made_an_object_to_compare_or_cast_is_the_interface() {
    // Loom's build makes an interface's value an object to compare it with none, or to cast it,
    // which comes back as the value itself.
    let interface = class("BPI_Counter");
    let thing = param("thing", json!({"kind": "interface", "class": interface}), "in");
    let seen = prop("Seen", t("bool"));
    let object = call("/Script/Engine.KismetSystemLibrary:Conv_InterfaceToObject", vec![local(thing.clone())]);
    let code = vec![let_(0, member("BP_Shop", seen.clone()), call("/Script/Engine.KismetMathLibrary:NotEqual_ObjectObject", vec![object, json!({"token": "NoObject"})]))];
    let bp = blueprint("BP_Shop", vec![seen], json!({}), vec![function("Ask", vec![thing], code, 10)]);
    let lifted = lift(&db(), vec![counter_interface(), bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    Seen = thing != none\n"), "{source}");
    compiles(&[source_of(&lifted, "/Game/Shop/BPI_Counter"), source]);
}

#[test]
fn a_for_each_loop_and_an_impure_cast_are_drawn_as_the_nodes_placed() {
    // Go runs a For Each Loop over Items, adding each to Total, and casts Thing to an Actor,
    // setting Total to 0 when the cast fails: what StandardMacros' ForEachLoop and an impure cast
    // node compile to.
    let items = prop("Items", array_ty(t("int")));
    let total = int_prop("Total");
    let thing = param("Thing", object_ty("/Script/CoreUObject.Object"), "in");
    let counter = int_prop("Temp_int_Loop_Counter_Variable");
    let index = int_prop("Temp_int_Array_Index_Variable");
    let length = int_prop("CallFunc_Array_Length_ReturnValue");
    let less = prop("CallFunc_Less_IntInt_ReturnValue", t("bool"));
    let item = int_prop("CallFunc_Array_Get_Item");
    let add = int_prop("CallFunc_Add_IntInt_ReturnValue");
    let cast = prop("K2Node_DynamicCast_AsActor", object_ty("/Script/Engine.Actor"));
    let ok = prop("K2Node_DynamicCast_bSuccess", t("bool"));
    let array_call = |f: &str, args: Vec<Value>| json!({"token": "Context", "object": {"token": "Object", "path": "/Script/Engine.Default__KismetArrayLibrary"}, "member": call(&format!("/Script/Engine.KismetArrayLibrary:{f}"), args), "fail_silent": false});
    let code = vec![
        json!({"at": 0, "token": "PushExecutionFlow", "to": 100}),
        let_(5, local(counter.clone()), int(0)),
        let_(10, local(index.clone()), int(0)),
        let_(15, local(length.clone()), array_call("Array_Length", vec![member("BP_Shop", items.clone())])),
        let_(20, local(less.clone()), math("Less_IntInt", vec![local(counter.clone()), local(length.clone())])),
        json!({"at": 25, "token": "PopExecutionFlowIfNot", "condition": local(less.clone())}),
        let_(30, local(index.clone()), local(counter.clone())),
        json!({"at": 35, "token": "PushExecutionFlow", "to": 60}),
        at(40, array_call("Array_Get", vec![member("BP_Shop", items.clone()), local(index.clone()), out_local(item.clone())])),
        let_(45, member("BP_Shop", total.clone()), local(item.clone())),
        json!({"at": 50, "token": "PopExecutionFlow"}),
        let_(60, local(add.clone()), math("Add_IntInt", vec![local(counter.clone()), int(1)])),
        let_(65, local(counter.clone()), local(add.clone())),
        jump(70, 15),
        let_(100, local(cast.clone()), json!({"token": "DynamicCast", "class": "/Script/Engine.Actor", "value": local(thing.clone())})),
        let_(105, local(ok.clone()), json!({"token": "Cast", "conversion": "object_to_bool", "value": local(cast.clone())})),
        jump_if_not(110, local(ok.clone()), 130),
        json!({"at": 120, "token": "Return"}),
        let_(130, member("BP_Shop", total.clone()), int(0)),
    ];
    let go = function("Go", vec![thing, counter, index, length, less, item, add, cast, ok], code, 140);
    let bp = blueprint("BP_Shop", vec![items, total], json!({}), vec![go]);

    let drawn = super::graphs(&db(), vec![bp]).unwrap().into_iter().next().unwrap().1.unwrap();
    use crate::ops::{NodeKind, Op};
    let kind_of = |id: &str| drawn.ops.iter().find_map(|op| match op {
        Op::Node { id: i, kind, .. } if i == id => Some(kind.clone()),
        _ => None,
    });
    let linked = |from: &str, to: &str| drawn.ops.iter().any(|op| matches!(op, Op::Link { from: f, to: t } if f.to_string() == from && t.to_string() == to));
    let node = |what: &str| drawn.ops.iter().find_map(|op| match op {
        Op::Node { id, kind: NodeKind::Generic { class, .. }, .. } if class.ends_with(what) => Some(id.clone()),
        _ => None,
    });
    let each = node("K2Node_MacroInstance").expect("a For Each Loop node");
    let cast = node("K2Node_DynamicCast").expect("a cast node");
    assert!(matches!(kind_of(&cast), Some(NodeKind::Generic { finish: None, .. })), "the cast has exec pins: {:?}", drawn.ops);
    assert!(linked("Go/entry.then", &format!("{each}.Exec")), "{:?}", drawn.ops);
    assert!(linked(&format!("{each}.Completed"), &format!("{cast}.execute")), "{:?}", drawn.ops);
    let sets: Vec<String> = drawn.ops.iter().filter_map(|op| match op {
        Op::Node { id, kind: NodeKind::Set { var, .. }, .. } if var == "Total" => Some(id.clone()),
        _ => None,
    }).collect();
    assert_eq!(sets.len(), 2, "{:?}", drawn.ops);
    assert!(linked(&format!("{each}.LoopBody"), &format!("{}.execute", sets[0])), "{:?}", drawn.ops);
    assert!(linked(&format!("{each}.Array Element"), &format!("{}.Total", sets[0])), "{:?}", drawn.ops);
    assert!(linked(&format!("{cast}.CastFailed"), &format!("{}.execute", sets[1])), "{:?}", drawn.ops);
    assert!(drawn.locals.get("Go").is_some_and(|l| l.is_empty()), "the macro's locals are its own: {:?}", drawn.locals);
}

#[test]
fn a_for_each_loop_with_break_whose_check_pops_is_drawn_with_its_break_and_self_from_a_self_node() {
    // Go runs a For Each Loop With Break over Items whose body breaks at once, then sets Owner to
    // itself: the compile a With Break makes when the compiler pushed its Completed first, so its
    // check pops as a plain loop's does.
    let items = prop("Items", array_ty(t("int")));
    let owner = prop("Owner", object_ty("/Script/CoreUObject.Object"));
    let hit = prop("Temp_bool_True_if_break_was_hit_Variable", t("bool"));
    let counter = int_prop("Temp_int_Loop_Counter_Variable");
    let index = int_prop("Temp_int_Array_Index_Variable");
    let length = int_prop("CallFunc_Array_Length_ReturnValue");
    let less = prop("CallFunc_Less_IntInt_ReturnValue", t("bool"));
    let not = prop("CallFunc_Not_PreBool_ReturnValue", t("bool"));
    let and = prop("CallFunc_BooleanAND_ReturnValue", t("bool"));
    let add = int_prop("CallFunc_Add_IntInt_ReturnValue");
    let array_call = |f: &str, args: Vec<Value>| json!({"token": "Context", "object": {"token": "Object", "path": "/Script/Engine.Default__KismetArrayLibrary"}, "member": call(&format!("/Script/Engine.KismetArrayLibrary:{f}"), args), "fail_silent": false});
    let code = vec![
        json!({"at": 0, "token": "PushExecutionFlow", "to": 100}),
        let_(5, local(hit.clone()), boolean(false)),
        let_(10, local(counter.clone()), int(0)),
        let_(15, local(index.clone()), int(0)),
        let_(20, local(not.clone()), math("Not_PreBool", vec![local(hit.clone())])),
        let_(25, local(length.clone()), array_call("Array_Length", vec![member("BP_Shop", items.clone())])),
        let_(30, local(less.clone()), math("Less_IntInt", vec![local(counter.clone()), local(length.clone())])),
        let_(35, local(and.clone()), math("BooleanAND", vec![local(not.clone()), local(less.clone())])),
        json!({"at": 40, "token": "PopExecutionFlowIfNot", "condition": local(and.clone())}),
        let_(45, local(index.clone()), local(counter.clone())),
        json!({"at": 50, "token": "PushExecutionFlow", "to": 70}),
        let_(55, local(hit.clone()), boolean(true)),
        json!({"at": 60, "token": "PopExecutionFlow"}),
        let_(70, local(add.clone()), math("Add_IntInt", vec![local(counter.clone()), int(1)])),
        let_(75, local(counter.clone()), local(add.clone())),
        jump(80, 20),
        let_(100, member("BP_Shop", owner.clone()), json!({"token": "Self"})),
        json!({"at": 110, "token": "Return"}),
    ];
    let go = function("Go", vec![hit, counter, index, length, less, not, and, add], code, 120);
    let bp = blueprint("BP_Shop", vec![items, owner], json!({}), vec![go]);

    let drawn = super::graphs(&db(), vec![bp]).unwrap().into_iter().next().unwrap().1.unwrap();
    use crate::ops::{NodeKind, Op};
    let linked = |from: &str, to: &str| drawn.ops.iter().any(|op| matches!(op, Op::Link { from: f, to: t } if f.to_string() == from && t.to_string() == to));
    let node = |what: &str| drawn.ops.iter().find_map(|op| match op {
        Op::Node { id, kind: NodeKind::Generic { class, properties, .. }, .. } if class.ends_with(what) => Some((id.clone(), properties.clone())),
        _ => None,
    });
    let (each, properties) = node("K2Node_MacroInstance").expect("a For Each Loop node");
    assert!(properties["MacroGraphReference"].contains(":ForEachLoopWithBreak\""), "{properties:?}");
    assert!(linked(&format!("{each}.LoopBody"), &format!("{each}.Break")), "{:?}", drawn.ops);
    let (me, _) = node("K2Node_Self").expect("a Self node");
    let set = drawn.ops.iter().find_map(|op| match op {
        Op::Node { id, kind: NodeKind::Set { var, .. }, .. } if var == "Owner" => Some(id.clone()),
        _ => None,
    }).expect("a set of Owner");
    assert!(linked(&format!("{me}.self"), &format!("{set}.Owner")), "{:?}", drawn.ops);
}

#[test]
fn a_transforms_rotation_on_a_drawn_pin_is_its_pitch_yaw_and_roll() {
    let near = |(p, y, r): (f64, f64, f64), (ep, ey, er): (f64, f64, f64)| (p - ep).abs() < 1e-6 && (y - ey).abs() < 1e-6 && (r - er).abs() < 1e-6;
    assert!(near(super::graph::rotator_of(0.0, 0.0, 0.0, 1.0), (0.0, 0.0, 0.0)));
    let h = std::f64::consts::FRAC_1_SQRT_2;
    assert!(near(super::graph::rotator_of(0.0, 0.0, h, h), (0.0, 90.0, 0.0)), "{:?}", super::graph::rotator_of(0.0, 0.0, h, h));
    // A pitch up is a turn the other way about Y, and at a pitch of 90 only yaw less roll counts.
    let (pitch, yaw, roll) = super::graph::rotator_of(0.0, -h, 0.0, h);
    assert!((pitch - 90.0).abs() < 1e-6 && ((yaw - roll + 360.0) % 360.0).abs() < 1e-6, "{:?}", (pitch, yaw, roll));
    assert!(near(super::graph::rotator_of(h, 0.0, 0.0, h), (0.0, 0.0, -90.0)), "{:?}", super::graph::rotator_of(h, 0.0, 0.0, h));
}

#[test]
fn a_drawn_latent_call_goes_on_where_its_latent_info_resumes() {
    // Pulse waits a second and then destroys the actor: the Delay node's Completed is wired to
    // where its LatentActionInfo resumes the event graph, and the node fills that info itself.
    let entry = int_param("EntryPoint", "in");
    let latent = json!({
        "token": "StructConst",
        "structure": "/Script/Engine.LatentActionInfo",
        "fields": [{"token": "SkipOffset", "to": 40}, int(1), {"token": "Name", "value": "ExecuteUbergraph_BP_Shop"}, self_()],
    });
    let delay = at(10, call("/Script/Engine.KismetSystemLibrary:Delay", vec![self_(), json!({"token": "Float", "value": 1.0}), latent]));
    let graph_code = vec![computed_jump(0, &entry), delay, json!({"at": 30, "token": "Return"}), virtual_call(40, "K2_DestroyActor")];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry], graph_code, 60);
    let pulse = event(function("Pulse", vec![], vec![call_graph(10)], 15));
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![graph, pulse]);

    let ops = super::graphs(&db(), vec![bp]).unwrap().into_iter().next().unwrap().1.unwrap().ops;
    use crate::ops::{NodeKind, Op};
    let call = |what: &str| ops.iter().find_map(|op| match op {
        Op::Node { id, kind: NodeKind::Call { function }, .. } if function.ends_with(what) => Some(id.clone()),
        _ => None,
    });
    let (delay, destroy) = (call(":Delay").expect("a Delay node"), call(":K2_DestroyActor").expect("a destroy node"));
    assert!(ops.iter().any(|op| matches!(op, Op::Link { from, to } if from.to_string() == format!("{delay}.then") && to.to_string() == format!("{destroy}.execute"))), "{ops:?}");
    assert!(!ops.iter().any(|op| matches!(op, Op::Default { pin, .. } if pin.to_string() == format!("{delay}.LatentInfo"))), "{ops:?}");
}

#[test]
fn a_drawn_loop_whose_check_starts_with_pure_nodes_is_wired_back_to_its_branch() {
    // Go adds one to Total while it is under ten: the jump back reaches the check's pure nodes,
    // which make no node, before the Branch after them is made.
    let total = int_prop("Total");
    let less = prop("CallFunc_Less_IntInt_ReturnValue", t("bool"));
    let add = int_prop("CallFunc_Add_IntInt_ReturnValue");
    let code = vec![
        let_(0, local(less.clone()), math("Less_IntInt", vec![member("BP_Shop", total.clone()), int(10)])),
        jump_if_not(5, local(less.clone()), 30),
        let_(10, local(add.clone()), math("Add_IntInt", vec![member("BP_Shop", total.clone()), int(1)])),
        let_(15, member("BP_Shop", total.clone()), local(add.clone())),
        jump(20, 0),
        json!({"at": 30, "token": "Return"}),
    ];
    let go = function("Go", vec![less, add], code, 40);
    let bp = blueprint("BP_Shop", vec![total], json!({}), vec![go]);

    let ops = super::graphs(&db(), vec![bp]).unwrap().into_iter().next().unwrap().1.unwrap().ops;
    use crate::ops::{NodeKind, Op};
    let id = |f: &dyn Fn(&NodeKind) -> bool| ops.iter().find_map(|op| match op {
        Op::Node { id, kind, .. } if f(kind) => Some(id.clone()),
        _ => None,
    });
    let branch = id(&|k| matches!(k, NodeKind::Generic { class, .. } if class.ends_with("K2Node_IfThenElse"))).expect("a branch");
    let set = id(&|k| matches!(k, NodeKind::Set { .. })).expect("a set");
    let linked = |from: &str, to: &str| ops.iter().any(|op| matches!(op, Op::Link { from: f, to: t } if f.to_string() == from && t.to_string() == to));
    assert!(linked("Go/entry.then", &format!("{branch}.execute")), "{ops:?}");
    assert!(linked(&format!("{set}.then"), &format!("{branch}.execute")), "the loop goes back: {ops:?}");
}

#[test]
fn an_event_bound_to_a_widgets_dispatcher_lifts_and_draws_once_from_its_binding() {
    // Go's OnClicked calls the class's BndEvt stub, which enters the event graph where it sets
    // Clicks: the stub is the bound event `on Go.OnClicked`, and its graph has one node for it.
    let go = prop("Go", object_ty("/Script/UMG.Button"));
    let clicks = int_prop("Clicks");
    let entry = int_param("EntryPoint", "in");
    let stub_name = "BndEvt__WBP_Panel_Go_K2Node_ComponentBoundEvent_0_OnButtonClickedEvent__DelegateSignature";
    let graph = function("ExecuteUbergraph_WBP_Panel", vec![entry.clone()], vec![computed_jump(0, &entry), let_(10, member("WBP_Panel", clicks.clone()), int(1)), json!({"at": 20, "token": "Return"})], 30);
    let stub = event(function(stub_name, vec![], vec![at(0, call(&format!("{}:ExecuteUbergraph_WBP_Panel", class("WBP_Panel")), vec![int(10)]))], 15));
    let tree = json!({"name": "Go", "class": "/Script/UMG.Button", "values": {}});
    let mut panel = widget_bp("WBP_Panel", vec![go, clicks], vec![graph, stub], Some(tree));
    class_of(&mut panel).dynamic_bindings = vec![serde_json::from_value(json!({
        "class": "/Script/Engine.ComponentDelegateBinding",
        "values": {"ComponentDelegateBindings": [{"ComponentPropertyName": "Go", "DelegatePropertyName": "OnClicked", "FunctionNameToBind": stub_name}]},
    })).unwrap()];

    let lifted = lift(&db(), vec![panel.clone()]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(source.contains("on Go.OnClicked {\n    Clicks = 1\n}\n"), "{source}");
    compiles(&[source]);
    let ops = super::graphs(&db(), vec![panel]).unwrap().into_iter().next().unwrap().1.unwrap().ops;
    use crate::ops::{NodeKind, Op};
    let events: Vec<&NodeKind> = ops.iter().filter_map(|op| match op {
        Op::Node { kind: k @ (NodeKind::BoundEvent { .. } | NodeKind::CustomEvent { .. } | NodeKind::Event { .. }), .. } => Some(k),
        _ => None,
    }).collect();
    assert!(matches!(events.as_slice(), [NodeKind::BoundEvent { component, dispatcher }] if component == "Go" && dispatcher == "OnClicked"), "{events:?}");
}

#[test]
fn a_sections_fixed_size_channels_are_each_set_by_index() {
    // A 2D transform section's Scale[2] is two channels, which the type dump gives as a fixed-size
    // array.
    let mut types: Value = serde_json::from_str(crate::fixtures::engine()).unwrap();
    types["classes"]["/Script/UMG.MovieScene2DTransformSection"]["properties"]["Scale"] =
        json!({"type": "array<struct:/Script/MovieScene.MovieSceneFloatChannel>", "dim": 2, "edit_only": true});
    let db = crate::types::TypeDb::parse(&types.to_string()).unwrap();
    let tree = json!({"name": "Window", "class": "/Script/UMG.Image", "values": {}});
    let vars = vec![prop("Window", object_ty("/Script/UMG.Image")), prop("hide", object_ty("/Script/UMG.WidgetAnimation"))];
    let mut panel = widget_bp("WBP_Panel", vars, vec![], Some(tree));
    let channel = |value: f64| json!({"Times": [{"Value": 0}], "Values": [{"Value": value, "InterpMode": "RCIM_Cubic"}]});
    class_of(&mut panel).animations = vec![serde_json::from_value(json!({
        "name": "hide",
        "values": {},
        "bindings": [{"widget": "Window", "tracks": [{
            "class": "/Script/UMG.MovieScene2DTransformTrack",
            "values": {},
            "sections": [{"class": "/Script/UMG.MovieScene2DTransformSection", "values": {"Scale": [channel(1.0), channel(0.5)]}}],
        }]}],
    }))
    .unwrap()];
    let lifted = lift(&db, vec![panel]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(source.contains("section MovieScene2DTransformSection(Scale: [MovieSceneFloatChannel("), "{source}");
    let doc = crate::lower::lower(&crate::syntax::parse(&source).unwrap(), "test.lm", &db).unwrap();
    let ops = serde_json::to_string(&doc.ops).unwrap();
    assert!(ops.contains(r#""name":"Scale[1].Values""#), "{ops}");
}

#[test]
fn a_handlers_parameter_the_editor_gave_a_default_is_written_without_it() {
    // The editor's compile of Loom's Loom_On_ReceiveTick keeps a default on its parameter, which
    // no cook keeps and only a function's parameter may have.
    let ticks = int_prop("Ticks");
    let entry = int_param("EntryPoint", "in");
    let held = prop("K2Node_Event_DeltaSeconds", t("float"));
    let handler_call = at(10, call(&format!("{}:{}", class("BP_Shop"), built::event_function("ReceiveTick")), vec![local(held.clone())]));
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry.clone(), held.clone()], vec![computed_jump(0, &entry), handler_call], 30);
    let stub_param = param("DeltaSeconds", t("float"), "in");
    let copy = json!({"token": "LetOnPersistentFrame", "variable": variable(&format!("{}:ExecuteUbergraph_BP_Shop", class("BP_Shop")), &held), "value": local(stub_param.clone())});
    let tick = protected_event(function("ReceiveTick", vec![stub_param], vec![at(0, copy), at(5, call_graph(10))], 15));
    let mut dt = param("DeltaSeconds", t("float"), "in");
    dt["default"] = json!(1.5);
    let handler = function(&built::event_function("ReceiveTick"), vec![dt], vec![let_(0, member("BP_Shop", ticks.clone()), int(1))], 20);
    let bp = blueprint("BP_Shop", vec![ticks], json!({}), vec![graph, tick, handler]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("on ReceiveTick(DeltaSeconds: float32) {\n"), "{source}");
    compiles(&[source]);
}

/// WBP_Panel with a button Go whose OnClicked calls the class's BndEvt stub, the stub entering
/// the event graph at 10, which `code` runs, and the class binding the stub to Go.OnClicked.
fn bound_panel(stub_params: Vec<Value>, mut functions: Vec<Value>) -> Asset {
    let go = prop("Go", object_ty("/Script/UMG.Button"));
    let clicks = int_prop("Clicks");
    let entry = int_param("EntryPoint", "in");
    let stub_name = "BndEvt__WBP_Panel_Go_K2Node_ComponentBoundEvent_0_OnButtonClickedEvent__DelegateSignature";
    let graph = function("ExecuteUbergraph_WBP_Panel", vec![entry.clone()], vec![computed_jump(0, &entry), let_(10, member("WBP_Panel", clicks.clone()), int(1)), json!({"at": 20, "token": "Return"})], 30);
    let stub = event(function(stub_name, stub_params, vec![at(0, call(&format!("{}:ExecuteUbergraph_WBP_Panel", class("WBP_Panel")), vec![int(10)]))], 15));
    functions.extend([graph, stub]);
    let tree = json!({"name": "Go", "class": "/Script/UMG.Button", "values": {}});
    let mut panel = widget_bp("WBP_Panel", vec![go, clicks], functions, Some(tree));
    class_of(&mut panel).dynamic_bindings = vec![serde_json::from_value(json!({
        "class": "/Script/Engine.ComponentDelegateBinding",
        "values": {"ComponentDelegateBindings": [{"ComponentPropertyName": "Go", "DelegatePropertyName": "OnClicked", "FunctionNameToBind": stub_name}]},
    })).unwrap()];
    panel
}

#[test]
fn a_bound_event_loom_built_into_a_function_of_its_own_is_that_function_alone() {
    // Loom's build made Loom_On_Go_OnClicked, which the stub's event graph calls: the function is
    // the handler, and the stub is not a second one.
    let clicks = int_prop("Clicks");
    let handler = function(&built::bound_function("Go", "OnClicked"), vec![], vec![let_(0, member("WBP_Panel", clicks), int(2))], 20);
    let lifted = lift(&db(), vec![bound_panel(vec![], vec![handler])]).unwrap();
    let panel = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert_eq!(panel.matches("on Go.OnClicked").count(), 1, "{panel}");
    assert!(panel.contains("on Go.OnClicked {\n    Clicks = 2\n}\n"), "{panel}");
    compiles(&[panel]);
}

#[test]
fn a_bound_events_parameter_its_stub_takes_by_reference_is_written_as_a_value() {
    // A dispatcher that passes a text passes it by const reference, which a handler takes as a
    // value.
    let lifted = lift(&db(), vec![bound_panel(vec![param("Text", t("text"), "ref")], vec![])]).unwrap();
    let panel = source_of(&lifted, "/Game/Shop/WBP_Panel");
    assert!(panel.contains("on Go.OnClicked(Text: text) {\n"), "{panel}");
}

#[test]
fn a_struct_named_by_its_path_is_made_by_its_path() {
    // A struct written by its path, as one whose name another type has, is made by that path too,
    // since its name would find the other or both.
    use crate::syntax::{Expr, ExprKind, Span};
    let made = Expr { kind: ExprKind::Make("/Game/Mods/Ground/S_Boost.S_Boost".into(), Vec::new()), span: Span::default() };
    assert_eq!(super::print::expr(&made), "/Game/Mods/Ground/S_Boost.S_Boost()");
}

#[test]
fn a_conversion_the_compiler_placed_between_two_vectors_is_the_value_it_converts() {
    // The editor's compile converts a Vector2D for a float pin with BlueprintTypeConversions,
    // which no Blueprint can call: the source wires the vector itself.
    let from = prop("From", struct_ty("/Script/CoreUObject.Vector2D"));
    let to = prop("To", struct_ty("/Script/CoreUObject.Vector2D"));
    let convert = call("/Script/Engine.BlueprintTypeConversions:ConvertFVector2dToFVector2f", vec![member("BP_Shop", from.clone())]);
    let go = function("Go", vec![], vec![let_(0, member("BP_Shop", to.clone()), convert)], 20);
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![from, to], json!({}), vec![go])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("fn Go() {\n    To = From\n}\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_conversion_the_compiler_placed_between_two_arrays_is_the_array_it_converts() {
    // The editor's compile converts an array of doubles for an array of floats with
    // BlueprintTypeConversions' ConvertArrayType, which no Blueprint can call: the source wires
    // the array itself.
    let from = prop("From", array_ty(t("double")));
    let to = prop("To", array_ty(t("float")));
    let convert = call("/Script/Engine.BlueprintTypeConversions:ConvertArrayType", vec![member("BP_Shop", from.clone())]);
    let go = function("Go", vec![], vec![let_(0, member("BP_Shop", to.clone()), convert)], 20);
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![from, to], json!({}), vec![go])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("fn Go() {\n    To = From\n}\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn an_enums_values_keep_their_names_and_their_localized_labels() {
    // The enum editor names each value NewEnumerator0 and on, and gives it a localized display
    // name, which Loom's input gives as a text with its key.
    let season = Asset::Enum(loom_cooked::Enum {
        path: format!("{FOLDER}/E_Season"),
        values: vec![
            loom_cooked::EnumValue {
                name: "NewEnumerator0".into(),
                value: 0,
                label: Some(loom_cooked::TextValue::Text(loom_cooked::Text::Localized { source: "Spring".into(), key: Some("BEEDEF".into()), namespace: Some(String::new()) })),
            },
            loom_cooked::EnumValue { name: "NewEnumerator1".into(), value: 1, label: Some(loom_cooked::TextValue::Source("Summer".into())) },
        ],
    });
    let lifted = lift(&db(), vec![season]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/E_Season");
    assert_eq!(source, "enum E_Season at /Game/Shop/E_Season {\n    NewEnumerator0 nsloctext(\"\", \"BEEDEF\", \"Spring\")\n    NewEnumerator1 \"Summer\"\n}\n");
    let built = crate::lower::tests::compile_together(&[&source]).unwrap();
    assert!(built[0].contains(r#"{"name":"NewEnumerator0","label":"NSLOCTEXT(\"\", \"BEEDEF\", \"Spring\")"}"#), "{}", built[0]);
    assert!(built[0].contains(r#"{"name":"NewEnumerator1","label":"INVTEXT(\"Summer\")"}"#), "{}", built[0]);
}

#[test]
fn a_new_widgets_pin_left_at_its_default_is_given_nothing() {
    // The compiler sets every exposed pin of Create Widget on the new widget, one left at its
    // default from a local of its own that nothing sets: the node is given nothing for it.
    let mut panel = blueprint("WBP_Panel", vec![exposed(editable(prop("Spot", struct_ty("/Script/CoreUObject.Vector2D"))))], json!({}), vec![]);
    class_of(&mut panel).widget = true;
    class_of(&mut panel).parent = "/Script/UMG.UserWidget".into();
    let panel_class = class("WBP_Panel");
    let made = prop("CallFunc_Create_ReturnValue", object_ty(&panel_class));
    let held = prop("Temp_struct_Variable", struct_ty("/Script/CoreUObject.Vector2D"));
    let shown = prop("Shown", object_ty(&panel_class));
    let create = call("/Script/UMG.WidgetBlueprintLibrary:Create", vec![self_(), json!({"token": "Object", "path": panel_class}), json!({"token": "NoObject"})]);
    let code = vec![
        let_(0, local(made.clone()), create),
        at(40, call("/Script/Engine.KismetSystemLibrary:SetStructurePropertyByName", vec![local(made.clone()), json!({"token": "Name", "value": "Spot"}), local(held.clone())])),
        let_(80, member("BP_Shop", shown.clone()), local(made.clone())),
    ];
    let shop = blueprint("BP_Shop", vec![shown], json!({}), vec![function("Open", vec![made, held], code, 100)]);
    let lifted = lift(&db(), vec![panel, shop]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("fn Open() {\n    Shown = create_widget(WBP_Panel)\n}\n"), "{shop}");
}

#[test]
fn a_widgets_bound_field_is_written_in_its_bind() {
    // The Details panel's Bind on the button's Visibility, to the Blueprint's variable Shown.
    let tree = json!({"name": "Score", "class": "/Script/UMG.Button", "values": {}});
    let shown = prop("Shown", json!({"kind": "enum", "enumeration": "/Script/UMG.ESlateVisibility"}));
    let mut bp = widget_bp("WBP_Score", vec![shown, prop("Score", object_ty("/Script/UMG.Button"))], vec![], Some(tree));
    class_of(&mut bp).widget_bindings = vec![loom_cooked::WidgetBinding { widget: "Score".into(), field: "Visibility".into(), path: vec!["Shown".into()] }];
    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/WBP_Score");
    assert!(source.contains("widget Score: Button bind(Visibility: Shown)\n"), "{source}");
    let built = compile_together(&[source]).unwrap_or_else(|e| panic!("{e}\n{source}"));
    assert!(built[0].contains(r#"{"op":"widget_binding","widget":"Score","field":"Visibility","path":["Shown"]}"#), "{}", built[0]);
}

#[test]
fn a_read_only_variable_is_a_readonly_var() {
    let mut limit = int_prop("Limit");
    limit["read_only"] = json!(true);
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![limit], json!({}), vec![])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("readonly var Limit: int\n"), "{source}");
    let built = compile_together(&[source]).unwrap_or_else(|e| panic!("{e}\n{source}"));
    assert!(built[0].contains(r#""read_only":true"#), "{}", built[0]);
}

#[test]
fn a_transient_variable_is_a_transient_var() {
    let mut cache = int_prop("Cache");
    cache["transient"] = json!(true);
    let mut limit = int_prop("Limit");
    limit["editable"] = json!(true);
    limit["read_only"] = json!(true);
    limit["transient"] = json!(true);
    let lifted = lift(&db(), vec![blueprint("BP_Shop", vec![cache, limit], json!({}), vec![])]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("transient var Cache: int\n"), "{source}");
    assert!(source.contains("editable readonly transient var Limit: int\n"), "{source}");
    let built = compile_together(&[source]).unwrap_or_else(|e| panic!("{e}\n{source}"));
    assert!(built[0].contains(r#""name":"Cache","type":"int","transient":true"#), "{}", built[0]);
    assert!(built[0].contains(r#""read_only":true,"transient":true"#), "{}", built[0]);
}

#[test]
fn a_loop_that_runs_while_two_values_are_equal_is_a_while_on_their_equality() {
    // Go loops while Count equals Limit: the compiler tests a == b and jumps out when it fails,
    // which comes back as `while Count == Limit`, not the negation of its negation.
    let count = int_prop("Count");
    let limit = int_prop("Limit");
    let equal = prop("CallFunc_EqualEqual_IntInt_ReturnValue", t("bool"));
    let add = int_prop("CallFunc_Add_IntInt_ReturnValue");
    let code = vec![
        let_(0, local(equal.clone()), math("EqualEqual_IntInt", vec![member("BP_Shop", count.clone()), member("BP_Shop", limit.clone())])),
        jump_if_not(10, local(equal.clone()), 50),
        let_(20, local(add.clone()), math("Add_IntInt", vec![member("BP_Shop", limit.clone()), int(1)])),
        let_(30, member("BP_Shop", limit.clone()), local(add.clone())),
        jump(40, 0),
    ];
    let bp = blueprint("BP_Shop", vec![count, limit], json!({}), vec![function("Go", vec![equal, add], code, 50)]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("    while Count == Limit {\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_const_by_reference_parameter_is_a_const_ref() {
    let mut state = param("State", struct_ty("/Script/Test.Trait"), "ref");
    state["constant"] = json!(true);
    let names = param("Names", array_ty(t("string")), "ref");
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![function("Show", vec![state, names], vec![], 0)]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("fn Show(State: const ref Trait, Names: ref array<string>)"), "{source}");
    let built = compile_together(&[source]).unwrap_or_else(|e| panic!("{e}\n{source}"));
    assert!(built[0].contains(r#""name":"State","type":"struct:/Script/Test.Trait","by_ref":true,"constant":true"#), "{}", built[0]);
    assert!(built[0].contains(r#""name":"Names","type":"array<string>","by_ref":true}"#), "{}", built[0]);
}

#[test]
fn a_const_parameter_not_passed_by_reference_is_refused() {
    let mut state = param("State", struct_ty("/Script/Test.Trait"), "in");
    state["constant"] = json!(true);
    let bp = blueprint("BP_Shop", vec![], json!({}), vec![function("Show", vec![state], vec![], 0)]);
    let lifted = lift(&db(), vec![bp]).unwrap();
    let failed = lifted.iter().find(|l| l.path == "/Game/Shop/BP_Shop").expect("BP_Shop");
    let err = format!("{:#}", failed.source.as_ref().unwrap_err());
    assert!(err.contains("const but not passed by reference"), "{err}");
}

#[test]
fn a_call_through_a_struct_members_object_is_looked_up_on_the_members_class() {
    // Go calls Wave on the BP_Pet held in a field of BP_Shop's struct variable, so Wave is BP_Pet's,
    // not BP_Shop's.
    let wave = function("Wave", vec![], vec![], 0);
    let pet_bp = blueprint("BP_Pet", vec![], json!({}), vec![wave]);
    let pet = field(object_ty(&class("BP_Pet")), "Pet", 0);
    let leash = Asset::Struct(loom_cooked::Struct {
        path: format!("{FOLDER}/S_Leash"),
        fields: vec![serde_json::from_value(pet.clone()).unwrap()],
        defaults: values(json!({})),
    });
    let held = prop("Held", struct_ty(&format!("{FOLDER}/S_Leash.S_Leash")));
    let through = json!({
        "token": "Context",
        "fail_silent": false,
        "object": {"token": "StructMember", "variable": variable(&format!("{FOLDER}/S_Leash.S_Leash"), &pet), "value": member("BP_Shop", held.clone())},
        "member": {"token": "VirtualCall", "function": "Wave", "args": []},
    });
    let go = function("Go", vec![], vec![at(0, through)], 20);
    let bp = blueprint("BP_Shop", vec![held], json!({}), vec![go]);

    let lifted = lift(&db(), vec![pet_bp, leash, bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("fn Go() {\n    Held.Pet.Wave()\n}\n"), "{source}");
    compiles(&[source_of(&lifted, "/Game/Shop/BP_Pet"), source_of(&lifted, "/Game/Shop/S_Leash"), source]);
}

#[test]
fn a_dispatcher_bound_unbound_and_cleared_is_bound_unbound_and_cleared() {
    // Bind Event, Unbind Event and Unbind All Events on a dispatcher compile to
    // EX_AddMulticastDelegate, EX_RemoveMulticastDelegate and EX_ClearMulticastDelegate, the
    // first two of a delegate bound to the function just before.
    let signature = format!("{}:Scored__DelegateSignature", class("BP_Shop"));
    let scored = prop("Scored", json!({"kind": "dispatcher", "signature": signature}));
    let points = int_param("Points", "in");
    let sig = function("Scored__DelegateSignature", vec![points.clone()], vec![], 0);
    let add = function("Add", vec![points], vec![], 10);
    let delegate = prop("K2Node_CreateDelegate_OutputDelegate", json!({"kind": "delegate", "signature": signature}));
    let removing = prop("K2Node_CreateDelegate_OutputDelegate_1", json!({"kind": "delegate", "signature": signature}));
    let code = vec![
        json!({"at": 0, "token": "BindDelegate", "function": "Add", "delegate": local(delegate.clone()), "object": self_()}),
        json!({"at": 10, "token": "AddMulticastDelegate", "dispatcher": member("BP_Shop", scored.clone()), "delegate": local(delegate.clone())}),
        json!({"at": 20, "token": "BindDelegate", "function": "Add", "delegate": local(removing.clone()), "object": self_()}),
        json!({"at": 30, "token": "RemoveMulticastDelegate", "dispatcher": member("BP_Shop", scored.clone()), "delegate": local(removing.clone())}),
        json!({"at": 40, "token": "ClearMulticastDelegate", "dispatcher": member("BP_Shop", scored.clone())}),
    ];
    let rewire = function("Rewire", vec![delegate, removing], code, 50);
    let bp = blueprint("BP_Shop", vec![scored], json!({}), vec![sig, add, rewire]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("fn Rewire() {\n    Scored.bind(Add)\n    Scored.unbind(Add)\n    Scored.unbind_all()\n}\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_set_by_name_on_a_new_widget_of_a_variable_it_does_not_expose_on_spawn_is_a_member_set() {
    // A Create Widget node keeps a pin of a variable that has since stopped being exposed on
    // spawn, which the compiler still sets by name after the call. No create_widget() can give
    // it, so it is the set it compiles to.
    let owner = exposed(editable(prop("Owner", object_ty("/Script/Engine.Actor"))));
    let chip = prop("Chip", object_ty("/Script/Engine.Actor"));
    let mut panel = blueprint("WBP_Panel", vec![owner, chip], json!({}), vec![]);
    class_of(&mut panel).widget = true;
    class_of(&mut panel).parent = "/Script/UMG.UserWidget".into();
    let panel_class = class("WBP_Panel");
    let made = prop("CallFunc_Create_ReturnValue", object_ty(&panel_class));
    let shown = prop("Shown", object_ty(&panel_class));
    let create = call("/Script/UMG.WidgetBlueprintLibrary:Create", vec![self_(), json!({"token": "Object", "path": panel_class}), json!({"token": "NoObject"})]);
    let by_name = |field: &str| call("/Script/Engine.KismetSystemLibrary:SetObjectPropertyByName", vec![local(made.clone()), json!({"token": "Name", "value": field}), self_()]);
    let code = vec![
        let_(0, local(made.clone()), create),
        at(40, by_name("Chip")),
        at(60, by_name("Owner")),
        let_(80, member("BP_Shop", shown.clone()), local(made.clone())),
    ];
    let shop = blueprint("BP_Shop", vec![shown], json!({}), vec![function("Open", vec![made], code, 100)]);
    let lifted = lift(&db(), vec![panel, shop]).unwrap();
    let shop = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(shop.contains("    let create = create_widget(WBP_Panel, Owner: self)\n    create.Chip = self\n    Shown = create\n"), "{shop}");
    compiles(&[shop, source_of(&lifted, "/Game/Shop/WBP_Panel")]);
}

#[test]
fn a_dispatcher_bound_to_another_objects_function_names_it_through_the_object() {
    // Create Event wired to another object makes a delegate of that object's function.
    let signature = format!("{}:Scored__DelegateSignature", class("BP_Shop"));
    let scored = prop("Scored", json!({"kind": "dispatcher", "signature": signature}));
    let points = int_param("Points", "in");
    let sig = function("Scored__DelegateSignature", vec![points.clone()], vec![], 0);
    let pet = blueprint("BP_Pet", vec![], json!({}), vec![function("Cheer", vec![points], vec![], 10)]);
    let other = prop("Pet", object_ty(&class("BP_Pet")));
    let delegate = prop("K2Node_CreateDelegate_OutputDelegate", json!({"kind": "delegate", "signature": signature}));
    let code = vec![
        json!({"at": 0, "token": "BindDelegate", "function": "Cheer", "delegate": local(delegate.clone()), "object": member("BP_Shop", other.clone())}),
        json!({"at": 10, "token": "AddMulticastDelegate", "dispatcher": member("BP_Shop", scored.clone()), "delegate": local(delegate.clone())}),
    ];
    let wire = function("Wire", vec![delegate], code, 20);
    let bp = blueprint("BP_Shop", vec![scored, other], json!({}), vec![sig, wire]);

    let lifted = lift(&db(), vec![pet, bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("fn Wire() {\n    Scored.bind(Pet.Cheer)\n}\n"), "{source}");
    compiles(&[source_of(&lifted, "/Game/Shop/BP_Pet"), source]);
}

#[test]
fn a_functions_local_takes_no_name_of_an_event_graph_variable() {
    // The event graph's Temp_int_Variable holds what BeginPlay left in it for Tick, so it is the
    // Blueprint's variable. Count's own local of the same compiler name is another.
    let entry = int_param("EntryPoint", "in");
    let kept = int_prop("Temp_int_Variable");
    let total = int_prop("Total");
    let graph_code = vec![
        computed_jump(0, &entry),
        let_(10, local(kept.clone()), int(3)),
        json!({"at": 20, "token": "Return"}),
        let_(30, member("BP_Shop", total.clone()), local(kept.clone())),
    ];
    let graph = function("ExecuteUbergraph_BP_Shop", vec![entry, kept.clone()], graph_code, 40);
    let begin_play = protected_event(function("ReceiveBeginPlay", vec![], vec![call_graph(10)], 15));
    let tick = protected_event(function("ReceiveTick", vec![param("DeltaSeconds", t("float"), "in")], vec![call_graph(30)], 15));
    let count_code = vec![
        let_(0, local(kept.clone()), math("Add_IntInt", vec![member("BP_Shop", total.clone()), int(1)])),
        let_(10, member("BP_Shop", total.clone()), local(kept.clone())),
        let_(20, member("BP_Shop", total.clone()), math("Add_IntInt", vec![local(kept.clone()), int(1)])),
    ];
    let count = function("Count", vec![kept], count_code, 30);
    let bp = blueprint("BP_Shop", vec![total], json!({}), vec![graph, begin_play, tick, count]);

    let lifted = lift(&db(), vec![bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("private var tempInt: int\n"), "{source}");
    assert!(source.contains("let tempInt2 = Total + 1\n"), "{source}");
    compiles(&[source]);
}

#[test]
fn a_field_of_a_pure_nodes_output_passed_by_reference_keeps_the_output_a_local() {
    // Find on a map, its value broken out to a function's parameter taken by reference, passes
    // the field of Find's output where it lies, so the output is a local and not inlined.
    let items = field(array_ty(t("int")), "Items", 0);
    let ring = Asset::Struct(loom_cooked::Struct { path: format!("{FOLDER}/S_Ring"), fields: vec![serde_json::from_value(items.clone()).unwrap()], defaults: values(json!({})) });
    let ring_ty = struct_ty(&format!("{FOLDER}/S_Ring.S_Ring"));
    let taken = param("ring", array_ty(t("int")), "ref");
    let size = int_param("ReturnValue", "return");
    let size_of = function("SizeOf", vec![taken, size.clone()], vec![let_(0, out_local(size.clone()), int(1))], 10);
    let waits = prop("Waits", json!({"kind": "map", "key": t("string"), "value": ring_ty.clone()}));
    let total = int_prop("Total");
    let found = prop("CallFunc_Map_Find_ReturnValue", t("bool"));
    let value = prop("CallFunc_Map_Find_Value", ring_ty);
    let sized = int_prop("CallFunc_SizeOf_ReturnValue");
    let find = json!({"token": "Context", "fail_silent": false, "object": {"token": "Object", "path": "/Script/Engine.Default__BlueprintMapLibrary"}, "member": call("/Script/Engine.BlueprintMapLibrary:Map_Find", vec![member("BP_Shop", waits.clone()), string("wood"), local(value.clone())])});
    let items_of = json!({"token": "StructMember", "variable": variable(&format!("{FOLDER}/S_Ring.S_Ring"), &items), "value": local(value.clone())});
    let code = vec![
        let_(0, local(found.clone()), find),
        let_(20, local(sized.clone()), json!({"token": "VirtualCall", "function": "SizeOf", "args": [items_of]})),
        let_(40, member("BP_Shop", total.clone()), local(sized.clone())),
    ];
    let count = function("Count", vec![found, value, sized], code, 60);
    let bp = blueprint("BP_Shop", vec![waits, total], json!({}), vec![size_of, count]);

    let lifted = lift(&db(), vec![ring, bp]).unwrap();
    let source = source_of(&lifted, "/Game/Shop/BP_Shop");
    assert!(source.contains("SizeOf(mapFindValue.Items)"), "{source}");
    compiles(&[source_of(&lifted, "/Game/Shop/S_Ring"), source]);
}
