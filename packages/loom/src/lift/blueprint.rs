//! A cooked Blueprint to a loom source: its header, variables, defaults, components,
//! dispatchers, functions and event handlers.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use serde_json::Value;

use super::bytecode::{Lx, Reader};
use super::code::{Code, Flow};
use super::emit::{self, Emitter, Returns};
use super::flow;
use super::print;
use super::input::{cook_only, Prop, PropTy};
use super::loom_built::{self, Waiting};
use super::program::{own_name, short, Blueprint, Callee, Dir, Function, Program};
use crate::syntax::{Access, AnimationSection, AnimationTrack, Expr, ExprKind, File, Interface, Item, NodeEvent, ParamDecl, Purity, Signature, Span, Stmt, TypeName, WidgetBind};

/// What holds a widget animation's tracks.
const MOVIE_SCENE: &str = "/Script/MovieScene.MovieScene";

/// The library that converts an interface's value to its object.
const SYSTEM_LIBRARY: &str = "/Script/Engine.KismetSystemLibrary";

fn tn(name: String) -> TypeName {
    TypeName { name, span: Span::default() }
}

/// Names the compiler gives the locals that hold values between nodes, which are folded back
/// into what reads them when every value they hold is pure.
fn is_temporary(cooked: &str) -> bool {
    cooked.starts_with("CallFunc_") || is_implicit_cast(cooked)
}

/// Whether a local is one the compiler makes to convert a value a node's pin is given, as a float
/// for a double, `K2Node_SetFieldsInStruct_panSpeed_ImplicitCast`. It is set just before the node
/// reads it, and the source wrote only the value, which a rebuild converts again into its own.
fn is_implicit_cast(cooked: &str) -> bool {
    let without_index = match cooked.rsplit_once('_') {
        Some((head, n)) if !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()) => head,
        _ => cooked,
    };
    cooked.starts_with("K2Node_") && without_index.ends_with("_ImplicitCast")
}

const CANVAS_PANEL: &str = "/Script/UMG.CanvasPanel";
const CANVAS_PANEL_SLOT: &str = "/Script/UMG.CanvasPanelSlot";
/// A canvas slot's offsets as the engine's `UCanvasPanelSlot` starts them, Left 0, Top 0, Right 100
/// and Bottom 30, which a cooked slot leaves out when they are still these.
const CANVAS_SLOT_OFFSETS: [(&str, f64); 4] = [("Left", 0.0), ("Top", 0.0), ("Right", 100.0), ("Bottom", 30.0)];

/// The name the editor gives an actor Blueprint's root.
const DEFAULT_ROOT: &str = "DefaultSceneRoot";
const SCENE_COMPONENT: &str = "/Script/Engine.SceneComponent";

/// The assets the editor keeps a Blueprint in, which hold its Class Settings.
const BLUEPRINT: &str = "/Script/Engine.Blueprint";
const WIDGET_BLUEPRINT: &str = "/Script/UMGEditor.WidgetBlueprint";

/// Whether a component is the root the editor gives every actor Blueprint, as it made it.
fn is_default_root(name: &str, class: &str, fields: &[(String, Expr)]) -> bool {
    name == DEFAULT_ROOT && class == SCENE_COMPONENT && fields.is_empty()
}

/// Whether an item other than a component's declaration names a member.
fn refers_to(item: &Item, member: &str) -> bool {
    match item {
        Item::Fn { body, .. } | Item::On { body, .. } | Item::Event { body, .. } => body.iter().any(|s| emit::mentions(s, member)),
        Item::Default { path, value, .. } => path.first().is_some_and(|p| p == member) || emit::mentions_expr(value, member),
        Item::Var { default: Some(value), .. } => emit::mentions_expr(value, member),
        _ => false,
    }
}

pub fn lift(program: &Program, bp: &Blueprint) -> Result<File> {
    let source = &bp.source;
    let cdo = &source.defaults;
    let native = program.native_ancestor(&bp.parent);

    let mut items = Vec::new();

    // The Blueprint asset's own settings, as the Class Settings panel sets them, which its compile
    // copied into the class.
    let asset = if bp.widget { WIDGET_BLUEPRINT } else { BLUEPRINT };
    let mut settings = Vec::new();
    for (name, value) in &source.settings {
        let (spelled, ty) = program.settable_spelled(asset, name)?.ok_or_else(|| refusal!(Unexpected, "setting {name}, which a {} does not have", short(asset)))?;
        let value = match program.saved(&ty, value).with_context(|| format!("setting {name}"))? {
            Some(v) => v,
            None => program.zero(&ty)?,
        };
        settings.push(Item::Setting { name: spelled, value, span: Span::default() });
    }

    // The interfaces the class implements that its parent does not already.
    let inherited = program.implemented(&bp.parent);
    for interface in bp.interfaces.iter().filter(|i| !inherited.contains(i)) {
        items.push(Item::Implements { interface: tn(program.class_name(interface)?), span: Span::default() });
    }
    items.extend(settings);

    // Components, from the construction script's nodes.
    let mut components = HashSet::new();
    let mut component_items = Vec::new();
    let mut default_root = false;
    // Whether a scene component other than the editor's root hangs under it: the editor drops its
    // root once another scene component is a root of its own, so one under it is there only
    // because the root is.
    let mut under_default_root = false;
    for c in &source.components {
        let (name, class) = (&c.name, &c.class);
        let fields = program.component_fields(&bp.path, c, &format!("component {name}"))?;
        components.insert(name.to_string());
        if is_default_root(name, class, &fields) {
            default_root = true;
        } else if program.is_subclass(class, SCENE_COMPONENT) {
            under_default_root = true;
        }
        // A component under the editor's default root goes there unasked, as one the Components
        // panel adds does.
        let parent = c.parent.as_deref().filter(|p| *p != DEFAULT_ROOT).map(own_name).transpose()?;
        component_items.push(Item::Component { name: own_name(name)?, class: tn(print::name(&program.class_name(class)?)), fields, parent, span: Span::default() });
    }

    // A widget Blueprint's tree, whose widgets are variables of it.
    let mut widget_items = Vec::new();
    if bp.widget {
        if let Some(canvas) = widget_tree(program, source, &mut widget_items).context("reading the widget tree")? {
            components.insert(canvas);
        }
        bind_widgets(source, &mut widget_items)?;
        for w in &widget_items {
            if let Item::Widget { name, .. } = w {
                components.insert(name.clone());
            }
        }
    }

    // A widget Blueprint's animations, each as its movie scene holds it. The widget compiler makes
    // the variable each has, of its name.
    let mut animation_items = Vec::new();
    for a in &source.animations {
        let name = own_name(&a.name)?;
        let what = format!("animation {name}");
        let fields = program.template_fields(MOVIE_SCENE, &a.values, &what)?;
        let mut tracks = Vec::new();
        for b in &a.bindings {
            if b.slot_widget.is_some() {
                not_yet!("{what}'s track of a named slot's content");
            }
            for t in &b.tracks {
                let mut sections = Vec::new();
                for section in &t.sections {
                    let fields = program.template_fields(&section.class, &section.values, &format!("{what}'s section"))?;
                    sections.push(AnimationSection { class: tn(print::name(&program.class_name(&section.class)?)), fields, span: Span::default() });
                }
                let fields = program.template_fields(&t.class, &t.values, &format!("{what}'s track"))?;
                tracks.push(AnimationTrack { widget: own_name(&b.widget)?, class: tn(print::name(&program.class_name(&t.class)?)), fields, sections, span: Span::default() });
            }
        }
        components.insert(a.name.clone());
        animation_items.push(Item::Animation { name, fields, tracks, span: Span::default() });
    }

    // The locals of the handlers loom's build made wait, which it made variables of the Blueprint.
    let waiting = loom_built::waiting_locals(bp)?;

    // Variables and dispatchers, from the class's own properties.
    let mut own = HashSet::new();
    for p in &source.properties {
        let prop = Prop::of(p)?;
        own.insert(prop.name.clone());
        if prop.name == "UberGraphFrame" || components.contains(&prop.name) {
            continue;
        }
        if waiting.values().flatten().any(|w| w.variable == prop.name) {
            continue;
        }
        match prop.ty {
            PropTy::MulticastDelegate => {
                let signature = format!("{}__DelegateSignature", prop.name);
                let f = source_function(source, &signature).ok_or_else(|| refusal!(Unexpected, "dispatcher {} with no signature", prop.name))?;
                let mut params = Vec::new();
                // A parameter the dispatcher passes by const reference, as Pass-by-Reference with
                // Const beside it makes one, is written `const ref`.
                for p in &f.properties {
                    let constant = p.constant;
                    let p = Prop::of(p)?;
                    params.push(ParamDecl { name: own_name(&p.name)?, ty: tn(program.type_name(&p.ty)?), by_ref: constant, constant, out: false, default: None });
                }
                items.push(Item::Dispatcher { name: own_name(&prop.name)?, params, doc: None, span: Span::default() });
            }
            _ => {
                let ty = program.type_name(&prop.ty).with_context(|| format!("variable {}", prop.name))?;
                let default = match cdo.get(&prop.name) {
                    Some(v) => program.literal(&prop.ty, v).with_context(|| format!("variable {}'s default", prop.name))?,
                    None => None,
                };
                items.push(Item::Var { name: own_name(&prop.name)?, ty: tn(ty), default, editable: prop.editable, spawn: prop.exposed, read_only: prop.read_only, transient: prop.transient, private: false, doc: None, span: Span::default() });
            }
        }
    }

    // The parent's properties this class gives defaults of its own.
    for (field, value) in cdo {
        if own.contains(field) || cook_only(field) {
            continue;
        }
        // Flags the widget compiler sets from whether the Blueprint implements a function,
        // which loom's compile sets the same way.
        let derived = match field.as_str() {
            "bHasScriptImplementedTick" => Some(bp.functions.contains_key("Tick")),
            "bHasScriptImplementedPaint" => Some(bp.functions.contains_key("OnPaint")),
            _ => None,
        };
        if let Some(expected) = derived {
            if value.as_bool() == Some(expected) {
                continue;
            }
            unexpected!("{field} set to {value}, which does not match what the Blueprint implements");
        }
        // A reference to one of the class default object's own subobjects, as an inherited
        // component's variable holds it, is the component the class makes from its parent's,
        // which every instance gets without a default.
        if value.as_str().is_some_and(|s| s.starts_with(&format!("{}.Default__", bp.path)) && s.contains(':')) {
            continue;
        }
        // The field is declared by a Blueprint parent or by the native class they derive from.
        let Some(ty) = program.settable_property(&bp.parent, field)? else {
            unexpected!("a default for {field}, which {} does not have", program.class_name(&bp.parent)?);
        };
        let mut value = value.clone();
        // The Blueprint compiler lets a Blueprint that handles Tick tick, so loom's does too.
        if field == "PrimaryActorTick" && bp.functions.contains_key("ReceiveTick") {
            if let Some(tick) = value.as_object_mut() {
                if tick.get("bCanEverTick") == Some(&Value::Bool(true)) {
                    tick.remove("bCanEverTick");
                }
            }
        }
        default_items(program, vec![field.clone()], &ty, &value, &mut items)?;
    }
    // What it sets on the components it inherits, as `default Component.Field`.
    for c in &source.inherited_components {
        let what = format!("inherited component {}", c.name);
        let (values, held) = program.subobject_values(&bp.path, c, &what)?;
        for (field, value) in &values {
            if cook_only(field) {
                continue;
            }
            let (spelled, ty) = program.settable_spelled(&c.class, field)?.ok_or_else(|| refusal!(Unexpected, "inherited component {}'s {field}, which its class does not have", c.name))?;
            default_items(program, vec![c.name.clone(), spelled], &ty, value, &mut items).with_context(|| what.clone())?;
        }
        // What its default subobjects set, through the field that holds each.
        for (path, ty, value) in held {
            default_items(program, [vec![c.name.clone()], path].concat(), &ty, value, &mut items).with_context(|| what.clone())?;
        }
    }
    items.extend(component_items);
    items.extend(widget_items);
    items.extend(animation_items);

    // Functions and event handlers.
    let ubergraph = source.functions.iter().find(|f| f.name.starts_with("ExecuteUbergraph_"));
    let mut names: Vec<&String> = bp.functions.keys().collect();
    // A function a dynamic binding binds, as an input event's, comes in the binding's order, which
    // is the order its nodes were made in and the build makes them in.
    let bound: HashMap<&str, usize> = source
        .dynamic_bindings
        .iter()
        .flat_map(|b| b.values.values().filter_map(Value::as_array).flatten())
        .filter_map(|entry| entry.get("FunctionNameToBind").and_then(Value::as_str))
        .enumerate()
        .map(|(i, f)| (f, i))
        .collect();
    names.sort_by_key(|n| (bp.functions[*n].stub.is_none(), bound.get(n.as_str()).copied().unwrap_or(usize::MAX), n.to_string()));
    let handlers: Vec<&String> = names.iter().copied().filter(|n| bp.functions[*n].stub.is_some()).collect();
    if !handlers.is_empty() && ubergraph.is_none() {
        unexpected!("event {} with no event graph", handlers[0]);
    }

    // The event graph's locals persist between events, so one that a handler reads before it
    // sets holds what another event left in it: it is the Blueprint's variable, in every
    // handler, and no handler may fold its value away or drop it as unread. Finding one can
    // show another, so the handlers are read again until no more are found.
    let mut shared: HashSet<String> = HashSet::new();
    let (read, graph_vars, by_ref, graph_compilers) = loop {
        let mut graph_vars: Vec<(String, PropTy)> = Vec::new();
        let mut read = Vec::new();
        let mut by_ref = HashSet::new();
        let mut graph_compilers = HashSet::new();
        if let Some(u) = ubergraph {
            let mut reader = Reader::new(program, bp, u)?;
            // The graph's copy of an event's parameter is read as the parameter, so a member of
            // the same name is read through self.
            reader.params_elsewhere(handlers.iter().flat_map(|cooked| bp.functions[*cooked].params.iter().map(|p| p.name.clone())));
            let code = reader.code(u).context("reading the event graph")?;
            for cooked in &handlers {
                let f = &bp.functions[*cooked];
                let stub = f.stub.as_ref().expect("a handler has an entry point");
                let vars = waiting.get(*cooked).map(Vec::as_slice).unwrap_or_default();
                let bound = super::program::bound_stubs(source)?.into_iter().find(|b| b.function == **cooked);
                read.push(handler(program, &native, &bp.parent, f, stub, &mut reader, &code, &shared, implements(program, &bp.class, &f.name), vars, &mut graph_vars, &source.dynamic_bindings, bound).with_context(|| format!("event {cooked}"))?);
            }
            graph_compilers = compilers(&reader);
            by_ref = reader.by_ref;
        }
        let found: HashSet<String> = graph_vars.iter().map(|(name, _)| name.clone()).collect();
        if found.is_subset(&shared) {
            break (read, graph_vars, by_ref, graph_compilers);
        }
        shared.extend(found);
    };
    // The names a local must not take: the Blueprint's own, and the event graph's variables it
    // makes its own.
    let mut reserved = members(bp);
    reserved.extend(graph_vars.iter().map(|(name, _)| name.to_lowercase()));
    for (mut item, locals) in read {
        if let Some(built) = loom_built::handler(program, bp, &item, &reserved)? {
            items.push(built);
            continue;
        }
        let locals: Vec<_> = locals.into_iter().filter(|(name, ..)| !shared.contains(name)).collect();
        // Only the handler's own locals are renumbered: the Blueprint's variables keep their names.
        let own: HashSet<String> = match &item {
            Item::On { body, .. } | Item::Event { body, .. } => graph_compilers.iter().filter(|n| !shared.contains(*n) && emit::mentions_any(body, n)).cloned().collect(),
            _ => HashSet::new(),
        };
        match &mut item {
            Item::On { body, .. } | Item::Event { body, .. } => {
                emit::declare(body, &locals, &by_ref, &HashSet::new());
                emit::drop_repeats(body);
                emit::renumber(body, &own, &reserved);
            }
            _ => unreachable!("a handler is an on or an event"),
        }
        // The editor makes an actor tick only for a Tick event that something is connected to,
        // so an empty one the original holds left its actor not ticking. Built, an empty handler
        // is connected, and the rebuild would tick. A native parent's ReceiveTick does nothing a
        // Blueprint does not add, so the handler is left out.
        if matches!(&item, Item::On { component: None, event, body, .. } if event == "ReceiveTick" && body.is_empty()) && bp.parent.starts_with("/Script/") {
            continue;
        }
        items.push(item);
    }
    for cooked in names.iter().filter(|n| bp.functions[**n].stub.is_none()) {
        if let Some(bound) = loom_built::bound_handler(program, bp, cooked, &reserved)? {
            items.push(bound);
            continue;
        }
        if loom_built::is_handler_function(bp, cooked)? {
            continue;
        }
        let f = &bp.functions[*cooked];
        let export = source_function(source, cooked).ok_or_else(|| refusal!(Unexpected, "function {cooked}, which the input does not hold"))?;
        items.push(function(program, bp, f, export, &reserved).with_context(|| format!("function {cooked}"))?);
    }

    // The event graph's variables that one event sets and another reads are the Blueprint's.
    let mut declared = HashSet::new();
    let mut vars = Vec::new();
    for (name, ty) in graph_vars {
        if declared.insert(name.clone()) {
            vars.push(Item::Var { name, ty: tn(program.type_name(&ty)?), default: None, editable: false, spawn: false, read_only: false, transient: false, private: true, doc: None, span: Span::default() });
        }
    }
    let at = items.iter().position(|i| !matches!(i, Item::Var { .. })).unwrap_or(items.len());
    items.splice(at..at, vars);

    // The root the editor gives every actor Blueprint, which loom's build keeps while it is the
    // only scene component, so the source declares it only to name it or to keep the scene
    // components under it.
    if default_root && !under_default_root && !items.iter().any(|i| refers_to(i, DEFAULT_ROOT)) {
        items.retain(|i| !matches!(i, Item::Component { name, .. } if name == DEFAULT_ROOT));
    }

    // Only a function's parameters have defaults. The editor's own compile keeps one on a
    // handler's function, as on Loom's `Loom_On_ReceiveEndPlay`, which no cook keeps.
    for item in &mut items {
        if let Item::On { params, .. } | Item::Event { params, .. } | Item::Dispatcher { params, .. } = item {
            params.iter_mut().for_each(|p| p.default = None);
        }
    }
    Ok(File { editor: false, name: bp.name.clone(), parent: program.class_name(&bp.parent)?, path: bp.path.clone(), items })
}

/// A widget Blueprint's tree as `widget` items: the root canvas's children placed on it, and each
/// panel's children in its block. Returns the root canvas's name, which loom makes itself.
/// Each widget binding, on the widget it binds a field of.
fn bind_widgets(source: &loom_cooked::Blueprint, items: &mut [Item]) -> Result<()> {
    for b in &source.widget_bindings {
        let widget = own_name(&b.widget)?;
        let Some(Item::Widget { binds, .. }) = items.iter_mut().find(|i| matches!(i, Item::Widget { name, .. } if *name == widget)) else {
            unexpected!("a binding of {}'s {}, which is no widget of the tree", b.widget, b.field);
        };
        if b.path.is_empty() {
            unexpected!("a binding of {}'s {} to nothing", b.widget, b.field);
        }
        let path = b.path.iter().map(|n| own_name(n)).collect::<Result<Vec<_>>>()?;
        binds.push(WidgetBind { field: b.field.clone(), path, span: Span::default() });
    }
    Ok(())
}

fn widget_tree(program: &Program, source: &loom_cooked::Blueprint, items: &mut Vec<Item>) -> Result<Option<String>> {
    let Some(root) = &source.widget_tree else { return Ok(None) };
    // A root canvas that is a variable of its own, which code may use, is written as the root
    // widget it is, with its children in its block, rather than as the canvas loom makes.
    let own_variable = root.values.get("bIsVariable") == Some(&Value::Bool(true)) && !loom_built::is_canvas(&root.name);
    // So is one that sets values of its own, such as its visibility, which the canvas loom makes
    // would not have.
    let sets_own = !loom_built::is_canvas(&root.name) && root.values.keys().any(|field| field != "bIsVariable" && !cook_only(field));
    if root.class == CANVAS_PANEL && !own_variable && !sets_own {
        // loom's widget Blueprints start with a root canvas, which the placed widgets go on, and
        // which `canvas` makes when none is.
        if root.slots.is_empty() {
            items.push(Item::Canvas { span: Span::default() });
        }
        for slot in &root.slots {
            let mut fields = slot_fields(program, slot, true)?;
            if fields.place.is_none() {
                // Placed at its offsets rounded, then given its exact layout, which the slot's
                // fields set after the place.
                let layout = slot.values.get("LayoutData").and_then(|l| l.get("Offsets"));
                fields.place = Some(canvas_offsets(layout).map(|v| v.round().max(0.0) as i64));
            }
            widget(program, &slot.content, None, None, fields, items)?;
        }
        if loom_built::is_canvas(&root.name) {
            return Ok(Some(root.name.clone()));
        }
        return own_name(&root.name).map(Some);
    }
    widget(program, root, None, None, SlotFields::default(), items)?;
    Ok(None)
}

#[derive(Default)]
struct SlotFields {
    place: Option<[i64; 4]>,
    fields: Vec<(String, Expr)>,
}

/// What a slot sets: for the root canvas, `on_root`, where its widget is. A slot of any other
/// canvas keeps its layout as a field, since `at` places a widget on the root canvas alone.
fn slot_fields(program: &Program, slot: &loom_cooked::Slot, on_root: bool) -> Result<SlotFields> {
    let class = &slot.class;
    let mut out = SlotFields::default();
    for (field, value) in &slot.values {
        if cook_only(field) {
            continue;
        }
        // A canvas slot at whole offsets from a top-left anchor is written `at x y size w h`.
        if on_root && field == "LayoutData" && slot.class == CANVAS_PANEL_SLOT {
            if let Some(place) = whole_place(value) {
                out.place = Some(place);
                continue;
            }
        }
        let p = program.db.editable_property(class, field).ok_or_else(|| refusal!(Unexpected, "{field}, which a {} does not have", short(&slot.class)))?;
        if let Some(lit) = program.saved(&PropTy::from_ty(&p.ty)?, value)? {
            out.fields.push((field.clone(), lit));
        }
    }
    Ok(out)
}

/// A canvas slot's layout as `at x y size w h`, when it only sets whole offsets that are not
/// negative, as `at` writes them.
fn whole_place(layout: &Value) -> Option<[i64; 4]> {
    let layout = layout.as_object()?;
    if layout.keys().any(|k| k != "Offsets") {
        return None;
    }
    let [left, top, right, bottom] = canvas_offsets(Some(layout.get("Offsets")?));
    let n = |v: f64| (v.fract() == 0.0 && v >= 0.0).then_some(v as i64);
    Some([n(left)?, n(top)?, n(right)?, n(bottom)?])
}

/// A canvas slot's offsets, Left, Top, Right and Bottom, each one the cook left out at the slot's
/// own, so `at` and `size` set it back to what the class gives.
fn canvas_offsets(offsets: Option<&Value>) -> [f64; 4] {
    CANVAS_SLOT_OFFSETS.map(|(k, default)| offsets.and_then(|o| o.get(k)).and_then(Value::as_f64).unwrap_or(default))
}

/// A widget, then the widgets on its slots and in its named slots. `named_slot` is the named slot
/// of the parent that holds it, when one does.
fn widget(program: &Program, w: &loom_cooked::Widget, parent: Option<String>, named_slot: Option<String>, slot: SlotFields, items: &mut Vec<Item>) -> Result<()> {
    let name = own_name(&w.name)?;
    let class = &w.class;
    let mut fields = Vec::new();
    for (field, value) in &w.values {
        if field == "bIsVariable" || cook_only(field) {
            continue;
        }
        // The editor gives each named slot a guid of its own when it makes one, as a build does
        // again, so a source never sets it.
        if field == "SlotGuid" && program.is_subclass(class, "/Script/UMG.NamedSlot") {
            continue;
        }
        // A named slot's widget is in the tree, as `named_slots` gives it, not a path in a value.
        if field == "NamedSlotBindings" {
            unexpected!("widget {name}'s NamedSlotBindings as a value, where the input gives a named slot's widget in its named_slots");
        }
        let (spelled, ty) = program.settable_spelled(class, field)?.ok_or_else(|| refusal!(Unexpected, "widget {name}'s {field}, which its class does not have"))?;
        if let Some(lit) = program.saved(&ty, value).with_context(|| format!("widget {name}'s {field}"))? {
            fields.push((spelled, lit));
        }
    }
    items.push(Item::Widget {
        name: name.clone(),
        class: tn(print::name(&program.class_name(class).with_context(|| format!("widget {name}"))?)),
        fields,
        slot: slot.fields,
        binds: Vec::new(),
        place: slot.place,
        parent,
        named_slot,
        span: Span::default(),
    });
    for s in &w.slots {
        let fields = slot_fields(program, s, false)?;
        widget(program, &s.content, Some(name.clone()), None, fields, items)?;
    }
    for n in &w.named_slots {
        widget(program, &n.content, Some(name.clone()), Some(own_name(&n.name)?), SlotFields::default(), items)?;
    }
    Ok(())
}

/// `default path = value`, a struct's fields each on its own line, so only those the class sets
/// are written.
fn default_items(program: &Program, path: Vec<String>, ty: &PropTy, value: &Value, items: &mut Vec<Item>) -> Result<()> {
    if let (PropTy::Struct(s), Value::Object(fields)) = (ty, value) {
        for (field, v) in fields {
            let (name, fty) = program.struct_field(s, field)?;
            let mut p = path.clone();
            p.push(name);
            default_items(program, p, &fty, v, items)?;
        }
        return Ok(());
    }
    let value = match program.saved(ty, value).with_context(|| format!("default {}", path.join(".")))? {
        Some(v) => v,
        None => program.zero(ty)?,
    };
    items.push(Item::Default { path, value, span: Span::default() });
    Ok(())
}

fn params(program: &Program, f: &Function, skip_return: bool) -> Result<Vec<ParamDecl>> {
    let defaults = program.param_defaults(f)?;
    let mut out = Vec::new();
    for p in &f.params {
        if p.cooked == "__WorldContext" || (skip_return && p.dir == Dir::Out && p.cooked == "ReturnValue") {
            continue;
        }
        out.push(ParamDecl {
            name: p.name.clone(),
            ty: tn(program.type_name(&p.ty).with_context(|| format!("parameter {}", p.cooked))?),
            by_ref: p.dir == Dir::Ref,
            constant: p.constant,
            out: p.dir == Dir::Out,
            default: defaults.get(&p.cooked).cloned(),
        });
    }
    Ok(out)
}

/// An override's parameters, passed as the function it overrides passes them. The compiled
/// override takes by reference what the parent takes by const reference, which a source passes
/// by value.
fn passed_as_parent_declares(program: &Program, parent: &str, f: &Function, params: &mut [ParamDecl]) {
    let Some((_, overridden)) = program.function(parent, &f.name) else { return };
    for decl in params.iter_mut().filter(|d| d.by_ref) {
        let Some(cooked) = f.params.iter().find(|p| p.name == decl.name).map(|p| p.cooked.as_str()) else { continue };
        let by_value = match &overridden {
            Callee::Native(sig) => sig.params.iter().any(|p| p.name == cooked && p.dir == "in"),
            Callee::Lifted(o) => o.params.iter().any(|p| p.cooked == cooked && (p.dir == Dir::In || p.constant)),
        };
        if by_value {
            decl.by_ref = false;
            decl.constant = false;
        }
    }
}

/// The type of the output called ReturnValue, which loom writes as the function's `-> Type`, as
/// it names the return pin of a function it builds. Any other output stays an `out` parameter.
fn single_return(f: &Function) -> Option<&PropTy> {
    f.params.iter().find(|p| p.dir == Dir::Out && p.cooked == "ReturnValue").map(|p| &p.ty)
}

/// Whether a function implements a function of an interface the class implements.
fn implements(program: &Program, class: &str, function: &str) -> bool {
    program.implemented(class).iter().any(|i| program.interface_declares(i, function))
}

/// A Blueprint Interface as an interface's source: each function's signature, in the order the
/// input gives them.
pub fn lift_interface(program: &Program, bp: &Blueprint) -> Result<Interface> {
    let mut functions = Vec::new();
    for source in &bp.source.functions {
        let Some(f) = bp.functions.get(&source.name) else { continue };
        if let Some(p) = f.params.iter().find(|p| p.dir == Dir::Ref) {
            cannot!("{}'s parameter {}, which is a ref, as an interface's function's cannot be yet", f.name, p.name);
        }
        let ret = single_return(f).map(|t| program.type_name(t)).transpose()?.map(tn);
        let params = params(program, f, ret.is_some()).with_context(|| format!("function {}", f.name))?;
        functions.push(Signature { name: f.name.clone(), params, ret, doc: None, span: Span::default() });
    }
    Ok(Interface { name: bp.name.clone(), path: bp.path.clone(), functions, doc: None, span: Span::default() })
}

/// A function the input holds, by its cooked name.
pub(super) fn source_function<'s>(source: &'s loom_cooked::Blueprint, name: &str) -> Option<&'s loom_cooked::Function> {
    source.functions.iter().find(|f| f.name == name)
}

/// A function, whose locals take none of the `reserved` names, in lower case: the Blueprint's
/// own and those of its variables.
pub(super) fn function(program: &Program, bp: &Blueprint, f: &Function, export: &loom_cooked::Function, reserved: &HashSet<String>) -> Result<Item> {
    let mut reader = Reader::new(program, bp, export)?;
    let ret = single_return(f).cloned();
    let result = ret.as_ref().map(|_| "result".to_string());
    for p in &f.params {
        let name = if p.cooked == "ReturnValue" && ret.is_some() { "result".to_string() } else { p.name.clone() };
        reader.names.insert(p.cooked.clone(), name);
    }
    let code = reader.code(export)?;
    let stack = reader.flow_stack();
    let flows = flow::structure(&code, None, &stack)?;
    reader.keep_flow_stack(&stack);
    let returns = match &result {
        Some(r) => Returns::Value(r.clone()),
        None => Returns::Plain,
    };
    let mut body = emit_body(program, &reader, &code, &flows, HashMap::new(), returns, &HashSet::new(), true)?;
    let own: HashMap<String, Vec<Expr>> = reader
        .locals
        .iter()
        .filter(|(c, p)| !p.is_param() && loom_built::out_holder(c).is_none())
        .map(|(c, p)| (reader.local_name(c), program.written_zeros(&p.ty)))
        .collect();
    let started = emit::drop_zero_starts(&mut body, &own);
    let mut locals = locals_of(program, &reader, f)?;
    // The return value is held in `result`, unless the source declares a local of that name
    // itself, as a source lifted before and built again does: then that local is the one.
    if let (Some(r), Some(ty)) = (&result, &ret) {
        if !locals.iter().any(|(name, ..)| name == r) {
            locals.push((r.clone(), tn(program.type_name(ty)?), program.zero(ty)?));
        }
    }
    // A struct, array or map local is the function's own copy, so its `let` from a place has its
    // type written, which keeps it a local rather than a name for the place it reads.
    let mut copies = reader.by_ref.clone();
    copies.extend(
        reader
            .locals
            .iter()
            .filter(|(_, p)| !p.is_param() && matches!(p.ty, PropTy::Struct(_) | PropTy::Array(_) | PropTy::Map(..)))
            .map(|(c, _)| reader.local_name(c)),
    );
    // A local the original never sets to its zero is declared with no value, so the build sets
    // it to nothing, as the editor's local starts at its zero; one it does set keeps that start.
    let unset: HashSet<String> = locals.iter().map(|(name, ..)| name.clone()).filter(|name| !started.contains(name)).collect();
    emit::declare(&mut body, &locals, &copies, &unset);
    emit::drop_repeats(&mut body);
    emit::renumber(&mut body, &compilers(&reader), reserved);
    let mut params = params(program, f, ret.is_some())?;
    passed_as_parent_declares(program, &bp.parent, f, &mut params);
    let ret = ret.map(|t| program.type_name(&t)).transpose()?.map(tn);
    // A function that overrides the parent's, or implements an interface's, is its handler.
    if f.overrides || implements(program, &bp.class, &f.name) {
        return Ok(Item::On { component: None, event: f.name.clone(), node: None, params, ret, body, span: Span::default() });
    }
    let access = match f.access {
        Some("private") => Access::Private,
        Some("protected") => Access::Protected,
        _ => Access::Public,
    };
    // `pure` and `pure mut` compile alike, so which was written is what the body does: a pure
    // function that changes what is outside it, which only `pure mut` lets it, was `pure mut`.
    let mut own: HashSet<String> = params.iter().map(|p| p.name.clone()).collect();
    own.extend(result.iter().cloned());
    let pure = match f.pure {
        false => Purity::Impure,
        true if reader.calls_impure || emit::assigns_outside(&body, &own) => Purity::PureMut,
        true => Purity::Pure,
    };
    Ok(Item::Fn { name: f.name.clone(), params, ret, body, doc: None, access, pure, constant: f.constant, span: Span::default() })
}

/// An event's or custom event's handler: the event graph from the event's entry point.
fn handler(
    program: &Program,
    native: &str,
    parent: &str,
    f: &Function,
    stub: &super::program::Stub,
    reader: &mut Reader,
    code: &Code<Vec<Lx>, Expr>,
    shared: &HashSet<String>,
    interface_fn: bool,
    vars: &[Waiting],
    graph_vars: &mut Vec<(String, PropTy)>,
    bindings: &[loom_cooked::DynamicBinding],
    bound: Option<super::program::ComponentBinding>,
) -> Result<(Item, Vec<(String, TypeName, Expr)>)> {
    for w in vars {
        reader.make_room(&w.local);
    }
    let stack = reader.flow_stack();
    let flows = flow::structure(code, Some(stub.entry), &stack)?;
    reader.keep_flow_stack(&stack);
    // The graph's copies of the event's parameters are the parameters, and the variables loom's
    // build made of its locals are the locals.
    let mut renames: HashMap<String, String> = vars.iter().map(|w| (w.variable.clone(), w.local.clone())).collect();
    for (copy, param) in &stub.copies {
        let name = f.params.iter().find(|p| &p.cooked == param).map(|p| p.name.clone()).unwrap_or_else(|| param.clone());
        renames.insert(reader.local_name(copy), name);
    }
    let mut body = emit_body(program, reader, code, &flows, renames.clone(), Returns::Plain, shared, false)?;
    // A waiting handler's local is its own, so a value set in it that nothing reads is not kept.
    emit::drop_unread(&mut body, &vars.iter().map(|w| w.local.clone()).collect());
    // A graph variable the handler reads before it sets holds what another event, or an earlier
    // run of this one, left in it, so it is the Blueprint's variable, not the handler's.
    let mut locals = Vec::new();
    for w in vars {
        locals.push((w.local.clone(), tn(program.type_name(&w.ty)?), program.zero(&w.ty)?));
    }
    let param_names: HashSet<String> = f.params.iter().map(|p| p.name.clone()).collect();
    for (name, ty, zero) in locals_of(program, reader, f)? {
        // The graph's copies of this event's parameters are the parameters themselves.
        if renames.contains_key(&name) || param_names.contains(&name) {
            continue;
        }
        let cooked = reader.locals.iter().find(|(c, _)| reader.local_name(c) == name).map(|(_, p)| p.ty.clone());
        let fields: Vec<String> = match &cooked {
            Some(PropTy::Struct(path)) => program.struct_field_names(path)?,
            _ => Vec::new(),
        };
        if emit::read_first(&body, &name, &fields) {
            if let Some(t) = cooked {
                graph_vars.push((name, t));
            }
        } else {
            locals.push((name, ty, zero));
        }
    }
    let mut params = params(program, f, false)?;
    passed_as_parent_declares(program, parent, f, &mut params);
    // An event a node compiled, which the class's dynamic bindings bind, is that node's handler.
    if let Some((node, event)) = node_event(bindings, &f.name)? {
        return Ok((Item::On { component: None, event: node.to_string(), node: Some(event), params, ret: None, body, span: Span::default() }, locals));
    }
    // An event bound to a dispatcher of one of the Blueprint's components or widgets.
    // Its parameters are named as values: the stub takes by const reference what the dispatcher
    // passes, such as a text, which a handler takes as a value.
    if let Some(b) = bound {
        params.iter_mut().for_each(|p| {
            p.by_ref = false;
            p.constant = false;
        });
        return Ok((Item::On { component: Some(own_name(&b.component)?), event: b.dispatcher, node: None, params, ret: None, body, span: Span::default() }, locals));
    }
    let is_event = f.overrides || program.db.event(native, &f.name).is_ok() || interface_fn;
    if is_event {
        return Ok((Item::On { component: None, event: f.name.clone(), node: None, params, ret: None, body, span: Span::default() }, locals));
    }
    // Anything else with an entry point in the event graph is a custom event, which may wait. A
    // custom event made from a dispatcher's signature, as Bind Event's Create Matching Event makes
    // one, takes by const reference what the dispatcher passes that way, and is written so.
    Ok((Item::Event { name: f.name.clone(), params, body, doc: None, span: Span::default() }, locals))
}

/// The event node whose exec output a function of the class is the event of, and what the handler
/// gives the node, from the class's dynamic bindings: an input key event, which an
/// `InputKeyDelegateBinding` binds to its key, is `on InputKey(InputKey: "V", ...).Pressed`. Only
/// what differs from the node's own defaults is given: no modifier, consuming the input, not
/// running while paused, and overriding a parent's binding of the key.
fn node_event(bindings: &[loom_cooked::DynamicBinding], function: &str) -> Result<Option<(&'static str, NodeEvent)>> {
    for binding in bindings {
        if binding.class != "/Script/Engine.InputKeyDelegateBinding" {
            continue;
        }
        let Some(Value::Array(entries)) = binding.values.get("InputKeyDelegateBindings") else {
            unexpected!("an InputKeyDelegateBinding with no InputKeyDelegateBindings");
        };
        for entry in entries {
            if entry.get("FunctionNameToBind").and_then(Value::as_str) != Some(function) {
                continue;
            }
            let flag = |value: Option<&Value>, name: &str| match value {
                Some(Value::Bool(b)) => Ok(*b),
                None => Ok(false),
                Some(other) => Err(refusal!(Unexpected, "{other} where {name} should be true or false")),
            };
            let chord = entry.get("InputChord");
            let Some(key) = chord.and_then(|c| c.get("Key")).and_then(|k| k.get("KeyName")).and_then(Value::as_str) else {
                unexpected!("input key event {function}, whose binding has no key");
            };
            let event = entry.get("InputKeyEvent").and_then(Value::as_str).unwrap_or_default();
            let output = match event.rsplit("::").next().unwrap_or_default() {
                "IE_Pressed" => "Pressed",
                "IE_Released" => "Released",
                other => not_yet!("an input key event on {other}"),
            };
            let e = |kind| Expr { kind, span: Span::default() };
            let mut properties = vec![("InputKey".to_string(), e(ExprKind::Str(key.to_string())))];
            for (field, property) in [("bCtrl", "bControl"), ("bAlt", "bAlt"), ("bShift", "bShift"), ("bCmd", "bCommand")] {
                if flag(chord.and_then(|c| c.get(field)), field)? {
                    properties.push((property.to_string(), e(ExprKind::Bool(true))));
                }
            }
            for (property, default) in [("bConsumeInput", true), ("bExecuteWhenPaused", false), ("bOverrideParentBinding", true)] {
                let set = match entry.get(property) {
                    None => default,
                    value => flag(value, property)?,
                };
                if set != default {
                    properties.push((property.to_string(), e(ExprKind::Bool(set))));
                }
            }
            return Ok(Some(("InputKey", NodeEvent { properties, output: output.to_string() })));
        }
    }
    Ok(None)
}

fn emit_body(
    program: &Program,
    reader: &Reader,
    code: &Code<Vec<Lx>, Expr>,
    flows: &[Flow<Vec<Lx>, Expr>],
    renames: HashMap<String, String>,
    returns: Returns,
    shared: &HashSet<String>,
    // Each run starts with every local at its zero, as a function's do; the event graph's keep
    // what the last event left in them.
    fresh: bool,
) -> Result<Vec<Stmt>> {
    let inline = inlinable(reader, code).difference(shared).cloned().collect();
    let mut emitter = Emitter::new(inline, renames.clone(), returns);
    let mut body = emitter.body(flows)?;
    // A compiler's local that only carries a value into a local of the source's own is that local.
    let temps: HashSet<String> = reader
        .locals
        .iter()
        .filter(|(c, p)| !p.is_param() && super::bytecode::readable(c) != **c && loom_built::out_holder(c).is_none())
        .map(|(c, _)| reader.local_name(c))
        .filter(|n| !shared.contains(n))
        .collect();
    // The locals that hold arrays, which `a = [...]` fills.
    let arrays: HashSet<String> = reader.locals.iter().filter(|(_, p)| matches!(p.ty, PropTy::Array(_))).map(|(c, _)| reader.local_name(c)).collect();
    let zeros: HashMap<String, Expr> = reader
        .locals
        .iter()
        .filter_map(|(c, p)| Some((reader.local_name(c), program.zero(&p.ty).ok()?)))
        .filter(|(n, _)| fresh && temps.contains(n))
        .collect();
    // A call's value that nothing reads is not kept: the call stands on its own.
    // Parameters are left alone: an out parameter is the function's output, which the body only
    // sets.
    let locals: HashSet<String> = reader
        .locals
        .iter()
        .filter(|(c, p)| !p.is_param() && loom_built::out_holder(c).is_none())
        .map(|(c, _)| reader.local_name(c))
        .filter(|n| !shared.contains(n))
        .collect();
    emit::drop_unread(&mut body, &locals);
    loom_built::row_reads(&mut body, &temps);
    let chosen: HashSet<String> = reader.locals.keys().filter(|c| loom_built::is_chosen(c)).map(|c| reader.local_name(c)).collect();
    let found: HashSet<String> = reader.locals.keys().filter(|c| loom_built::is_found(c)).map(|c| reader.local_name(c)).collect();
    loom_built::chosen_values(&mut body, &chosen, &found);
    let spread: HashSet<String> = if fresh { reader.locals.keys().map(|c| reader.local_name(c)).collect() } else { HashSet::new() };
    let structs: HashMap<String, emit::StructZeros> = reader
        .locals
        .iter()
        .filter(|(c, _)| temps.contains(&reader.local_name(c)))
        .filter_map(|(c, p)| {
            let PropTy::Struct(path) = &p.ty else { return None };
            let fields = program.struct_fields(path).ok()?.into_iter().map(|(f, ty)| (f, program.written_zeros(&ty))).collect();
            Some((reader.local_name(c), (program.type_name(&p.ty).ok()?, fields)))
        })
        .collect();
    emit::merge_copies(&mut body, &temps, &zeros, &spread);
    // A local passed by reference stays one, since the parameter takes only a variable.
    // So is one a call's out argument sets.
    let out_args: HashSet<String> = reader.out_args.iter().map(|c| reader.local_name(c)).collect();
    let values: HashSet<String> = temps.iter().filter(|n| !reader.by_ref.contains(*n) && !out_args.contains(*n)).cloned().collect();
    let structs: HashMap<String, emit::StructZeros> = structs.into_iter().filter(|(n, _)| values.contains(n)).collect();
    emit::struct_literals(&mut body, &structs);
    // A local filled a item at a time is passed by reference to Add, and not once the fill is its
    // literal, so the constants are read again after.
    let constants: HashSet<String> = temps.iter().filter(|n| !out_args.contains(*n)).cloned().collect();
    // Until neither finds anything more. Each round that does removes a statement, or makes a
    // lone Clear a literal once, so there are no more such rounds than statements.
    let rounds = statements(&body) + 1;
    let mut settled = false;
    for _ in 0..rounds {
        let before = body.clone();
        emit::inline_constants(&mut body, &constants, &reader.by_ref);
        emit::array_literals(&mut body, &temps, &arrays);
        if body == before {
            settled = true;
            break;
        }
    }
    if !settled {
        unexpected!("constants and array literals that kept changing after {rounds} rounds");
    }
    emit::format_texts(&mut body, &temps);
    let mut names = HashMap::new();
    for step in crate::builtins::CONVERSIONS.iter().filter(|c| c.steps.len() > 1).flat_map(|c| c.steps) {
        names.insert(step.class, program.class_value(step.class)?);
    }
    emit::conversions(&mut body, &names);
    emit::texts_made_again(&mut body);
    emit::interface_objects(&mut body, &program.class_value(SYSTEM_LIBRARY)?);
    emit::enum_calls(&mut body, &reader.enum_calls, &program.class_value("/Script/Engine.KismetMathLibrary")?);
    // An array written out may now be copied into the source's own local.
    emit::merge_copies(&mut body, &temps, &zeros, &spread);
    // The macros' loops, whose counters are this body's alone, and loom's own, are loom's `for`.
    // A waiting handler's index is a variable of the Blueprint, renamed to the handler's local.
    let indices: HashSet<String> = reader
        .locals
        .keys()
        .filter(|c| loom_built::is_index(c))
        .map(|c| reader.local_name(c))
        .chain(renames.iter().filter(|(variable, _)| loom_built::is_index(variable)).map(|(_, local)| local.clone()))
        .collect();
    super::loops::recover(&mut body, &locals, &indices);
    let mut taken = emit::names(&body);
    taken.extend(members(reader.bp));
    taken.extend(reader.names.values().map(|n| n.to_lowercase()));
    emit::choices_before_operators(&mut body, &mut taken);
    Ok(body)
}

/// How many statements a body holds, its blocks' included.
fn statements(body: &[Stmt]) -> usize {
    body.iter()
        .map(|s| {
            1 + match s {
                Stmt::If { then, otherwise, .. } => statements(then) + statements(otherwise),
                Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => statements(body),
                Stmt::Labelled { looped, .. } => statements(std::slice::from_ref(looped)),
                Stmt::Match { arms, otherwise, .. } => {
                    arms.iter().map(|(_, b)| statements(b)).sum::<usize>() + otherwise.as_deref().map_or(0, statements)
                }
                _ => 0,
            }
        })
        .sum()
}

/// The names the Blueprint itself has, in lower case, which a local must not take in any case.
fn members(bp: &Blueprint) -> HashSet<String> {
    let mut names: HashSet<String> = bp.functions.values().map(|f| f.name.clone()).collect();
    names.extend(bp.source.properties.iter().map(|p| p.name.clone()));
    names.iter().map(|n| n.to_lowercase()).collect()
}

/// The locals the compiler named, rather than the source, by the names the lift gives them.
fn compilers(reader: &Reader) -> HashSet<String> {
    reader
        .locals
        .iter()
        .filter(|(c, p)| !p.is_param() && super::bytecode::readable(c) != **c && loom_built::out_holder(c).is_none())
        .map(|(c, _)| reader.local_name(c))
        .chain(reader.records.iter().cloned())
        .collect()
}

/// The compiler's temporaries that only ever hold a pure value, which are read where they are
/// used rather than declared. One with a field or an item set, as Set Members does to a pure
/// node's output it is wired to, holds a value of its own and is declared.
fn inlinable(reader: &Reader, code: &Code<Vec<Lx>, Expr>) -> HashSet<String> {
    let mut impure = HashSet::new();
    let mut assigned = HashSet::new();
    for (_, insn) in &code.insns {
        let stmts = match insn {
            super::code::Insn::Stmt(s) => s,
            super::code::Insn::Latent { call, .. } => call,
            _ => continue,
        };
        for lx in stmts {
            if let Lx::Assign { target, pure, .. } = lx {
                match &target.kind {
                    ExprKind::Name(n) => {
                        assigned.insert(n.clone());
                        if !pure {
                            impure.insert(n.clone());
                        }
                    }
                    _ => {
                        if let Some(n) = set_within(target) {
                            impure.insert(n.to_string());
                        }
                    }
                }
            }
        }
    }
    reader
        .locals
        .keys()
        .filter(|c| is_temporary(c))
        .map(|c| reader.local_name(c))
        .filter(|n| assigned.contains(n) && !impure.contains(n) && !reader.by_ref.contains(n))
        .collect()
}

/// The variable a field or an item is set within, as `v` for `v.Field[2] = x`.
fn set_within(target: &Expr) -> Option<&str> {
    match &target.kind {
        ExprKind::Member(inner, _) | ExprKind::Index(inner, _) => match &inner.kind {
            ExprKind::Name(n) => Some(n),
            _ => set_within(inner),
        },
        _ => None,
    }
}

/// The function's locals that are not its parameters, each with its type and zero, for those
/// the body uses to be declared.
fn locals_of(program: &Program, reader: &Reader, f: &Function) -> Result<Vec<(String, TypeName, Expr)>> {
    let params: HashSet<&str> = f.params.iter().map(|p| p.cooked.as_str()).collect();
    let mut out = Vec::new();
    let mut cooked: Vec<&String> = reader.locals.keys().collect();
    cooked.sort();
    for c in cooked {
        let prop = &reader.locals[c];
        if params.contains(c.as_str()) || prop.is_param() || c == "__WorldContext" {
            continue;
        }
        // The local loom's build holds an out parameter in is the parameter.
        if loom_built::out_holder(c).is_some_and(|p| params.contains(p)) {
            continue;
        }
        if matches!(prop.ty, PropTy::Delegate | PropTy::MulticastDelegate) {
            continue;
        }
        let ty = program.type_name(&prop.ty).with_context(|| format!("local {c}"));
        let zero = program.zero(&prop.ty);
        match (ty, zero) {
            (Ok(ty), Ok(zero)) => out.push((reader.local_name(c), tn(ty), zero)),
            // A local of a type loom cannot declare is an error only if the body uses it, which
            // declaring finds out.
            (Err(err), _) | (_, Err(err)) => {
                out.push((reader.local_name(c), tn(format!("<{err}>")), Expr { kind: ExprKind::Null, span: Span::default() }))
            }
        }
    }
    Ok(out)
}
