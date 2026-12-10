//! A Blueprint that loom's own build made, read back as the source that made it. The build names
//! what it adds with [`crate::built`], in names a source cannot write, and each rule here starts
//! from one of those names, so none of them changes the lift of a Blueprint loom did not build.
//!
//! - `on event` is built into a function of its own, which the event only calls, and so is
//!   `on component.dispatcher`, which the bound event's stub only calls.
//! - A handler that waits is built into the event graph, with its locals as the Blueprint's
//!   variables.
//! - An out parameter is held in a local while the function runs.
//! - A widget Blueprint's root is a canvas of loom's.
//! - The build's own locals, such as a `for`'s index, are named for what they hold, and a counted
//!   `for`'s counter keeps the source's name for it.
//! - `for item in items` counts an index of the build's from 0, stepped at the end of each pass.
//! - `get_row` reads the row into a local of its own, then sets the source's from it where the
//!   row is found.
//! - An `if` expression, a `match` expression and `get_row` as a value each set a local of the
//!   build's on each way out, which the value is read from.
//! - A call through an interface value is a Message node, which casts the value's object back to
//!   the interface and sets the outputs to their zeros where the cast fails. This rule starts from
//!   that shape rather than a name, as the compiler names what it adds.

use std::collections::{HashMap, HashSet};

use anyhow::{Context, Result};
use loom_cooked::Expr as Cooked;

use super::blueprint::{function, source_function};
use super::emit::{each_expr, mentions, mentions_any, mentions_expr};
use super::input::{Prop, PropTy};
use super::loops::{assigns, continues, e, replace_stmt, sets, steps, Converted};
use super::program::{own_name, Blueprint, Program};
use crate::built::{self, Local};
use crate::syntax::{BinaryOp, Expr, ExprKind, Item, Span, Stmt, UnaryOp};

/// A local of a handler that waits, which the build made a variable of the Blueprint.
pub struct Waiting {
    /// The Blueprint's variable.
    pub variable: String,
    /// The handler's local, by the name the source reads it by.
    pub local: String,
    pub ty: PropTy,
}

/// The locals of each handler that waits, by the handler's cooked name.
pub fn waiting_locals(bp: &Blueprint) -> Result<HashMap<String, Vec<Waiting>>> {
    let handlers: Vec<&String> = bp.functions.iter().filter(|(_, f)| f.stub.is_some()).map(|(cooked, _)| cooked).collect();
    let mut waiting: HashMap<String, Vec<(Waiting, bool)>> = HashMap::new();
    for p in &bp.source.properties {
        let prop = Prop::of(p)?;
        // A variable is named for a handler it starts with, and of two such handlers, one's name
        // is the start of the other's; the longer is the handler.
        let Some((handler, local)) =
            handlers.iter().filter_map(|h| built::waiting_local(&prop.name, h).map(|local| (*h, local))).max_by_key(|(h, _)| h.len())
        else {
            continue;
        };
        // The build's own locals are named for what they hold once the source's are named.
        // A counted `for`'s counter keeps the source's name for it.
        let (name, built) = match (Local::of(local), built::counted(local)) {
            (Some(kind), _) => (kind.readable(), true),
            (None, Some(counter)) => (own_name(counter)?, false),
            (None, None) => (own_name(local)?, false),
        };
        waiting.entry(handler.clone()).or_default().push((Waiting { variable: prop.name.clone(), local: name, ty: prop.ty }, built));
    }
    // Two of a handler's locals may be named for the same, such as the source's `arrayIndex` and
    // two `for` indices of the build's, which are told apart by a number, as other clashes are.
    let mut named = HashMap::new();
    for (handler, mut locals) in waiting {
        locals.sort_by(|(a, x), (b, y)| x.cmp(y).then_with(|| a.variable.cmp(&b.variable)));
        let mut taken: HashSet<String> = HashSet::new();
        let mut out = Vec::new();
        for (mut w, _) in locals {
            let base = w.local.clone();
            let mut n = 1;
            while !taken.insert(w.local.to_lowercase()) {
                n += 1;
                w.local = format!("{base}{n}");
            }
            out.push(w);
        }
        named.insert(handler, out);
    }
    Ok(named)
}

/// Whether a function is one an `on` handler of the Blueprint was built into, which is read as
/// the handler rather than on its own.
pub fn is_handler_function(bp: &Blueprint, cooked: &str) -> Result<bool> {
    // An event node's handler is read with the event its node compiled, which only calls it.
    if built::node_handled(cooked).is_some() {
        return Ok(true);
    }
    let Some(event) = built::handled_event(cooked) else { return Ok(false) };
    if bp.functions.get(event).is_none_or(|f| f.stub.is_none()) {
        unexpected!("function {cooked}, which handles no event of the Blueprint");
    }
    Ok(true)
}

/// The handler `on component.dispatcher` was built into, read back as that handler, when the
/// function is one: a function named for a component or widget of the Blueprint and a dispatcher
/// its class has, which the bound event's stub only calls.
pub fn bound_handler(program: &Program, bp: &Blueprint, cooked: &str, reserved: &HashSet<String>) -> Result<Option<Item>> {
    let Some(handled) = built::handled_event(cooked) else { return Ok(None) };
    if bp.functions.get(handled).is_some_and(|f| f.stub.is_some()) {
        return Ok(None);
    }
    let mut holders = Vec::new();
    for p in &bp.source.properties {
        if let PropTy::Object(class) = Prop::of(p)?.ty {
            holders.push((p.name.clone(), class));
        }
    }
    // A component is a variable of the Blueprint too, so it is one holder.
    for c in &bp.source.components {
        if !holders.iter().any(|(name, _)| *name == c.name) {
            holders.push((c.name.clone(), c.class.clone()));
        }
    }
    let mut found = None;
    for (holder, class) in holders {
        let Some(dispatcher) = handled.strip_prefix(holder.as_str()).and_then(|rest| rest.strip_prefix('_')) else { continue };
        if program.has_dispatcher(&class, dispatcher)? {
            if found.is_some() {
                unexpected!("function {cooked}, which handles a dispatcher of more than one of the Blueprint's members");
            }
            found = Some((holder, dispatcher.to_string()));
        }
    }
    let Some((component, dispatcher)) = found else { return Ok(None) };
    let f = &bp.functions[cooked];
    let export = source_function(&bp.source, cooked).ok_or_else(|| refusal!(Unexpected, "function {cooked}, which the input does not hold"))?;
    let Item::Fn { params, body, .. } = function(program, bp, f, export, reserved).with_context(|| format!("function {cooked}"))? else {
        unexpected!("function {cooked}, which overrides the parent's")
    };
    Ok(Some(Item::On { component: Some(own_name(&component)?), event: dispatcher, node: None, params, ret: None, body, span: Span::default() }))
}

/// A function's name as the input gives it, which a handler's function keeps.
pub fn keeps_name(cooked: &str) -> bool {
    built::handled_event(cooked).is_some()
}

/// An `on` handler read from the event graph, as the function it was built into, when it was: the
/// event only calls that function, which is the handler's body.
pub fn handler(program: &Program, bp: &Blueprint, item: &Item, reserved: &HashSet<String>) -> Result<Option<Item>> {
    // An event node's handler: the event its node compiled only calls the function the handler
    // was built into.
    if let Item::On { component: None, event, node: Some(node), body, .. } = item {
        let [Stmt::Expr(Expr { kind: ExprKind::Call(called, ..), .. })] = body.as_slice() else { return Ok(None) };
        if built::node_handled(called).is_none_or(|(n, _)| n != event) {
            return Ok(None);
        }
        let Some(f) = bp.functions.get(called) else { return Ok(None) };
        let export = source_function(&bp.source, called).ok_or_else(|| refusal!(Unexpected, "function {called}, which the input does not hold"))?;
        let Item::Fn { params, body, .. } = function(program, bp, f, export, reserved).with_context(|| format!("{event}'s handler {called}"))? else {
            unreachable!("{called} overrides nothing")
        };
        return Ok(Some(Item::On { component: None, event: event.clone(), node: Some(node.clone()), params, ret: None, body, span: Span::default() }));
    }
    let Item::On { component: None, event, body, .. } = item else { return Ok(None) };
    let name = built::event_function(event);
    let Some(f) = bp.functions.get(&name) else { return Ok(None) };
    if !matches!(body.as_slice(), [Stmt::Expr(Expr { kind: ExprKind::Call(called, ..), .. })] if *called == name) {
        unexpected!("event {event}, which does more than call {name}");
    }
    let export = source_function(&bp.source, &name).ok_or_else(|| refusal!(Unexpected, "function {name}, which the input does not hold"))?;
    let Item::Fn { params, body, .. } = function(program, bp, f, export, reserved).with_context(|| format!("event {event}"))? else {
        unreachable!("{name} overrides nothing")
    };
    Ok(Some(Item::On { component: None, event: event.clone(), node: None, params, ret: None, body, span: Span::default() }))
}

/// The parameter a local holds while the function runs, when the build made it to.
pub fn out_holder(cooked: &str) -> Option<&str> {
    built::out_param(cooked)
}

/// Whether a widget Blueprint's root is the build's canvas.
pub fn is_canvas(name: &str) -> bool {
    name == built::canvas()
}

/// A name for one of the build's locals, which says what it holds, as the compiler's are named.
pub fn local_name(cooked: &str) -> Option<String> {
    if let Some(counter) = built::counted(cooked) {
        return Some(counter.to_string());
    }
    Local::of(cooked).map(Local::readable)
}

/// Whether a local is one the build sets to a value it chose, on each way out of the choice: an
/// `if` or a `match` expression's, or whether `get_row` found its row.
pub fn is_chosen(cooked: &str) -> bool {
    matches!(Local::of(cooked), Some(Local::If | Local::Match | Local::Found))
}

/// Whether a local is the build's record of whether `get_row` found its row.
pub fn is_found(cooked: &str) -> bool {
    Local::of(cooked) == Some(Local::Found)
}

/// Reads each value the build chose into a local of its own back as the expression that chose it,
/// where the next statement reads the local once: `if c { v = a } else { v = b }`, then a read of
/// `v`, is `if c { a } else { b }` where `v` was read. Whether `get_row` found its row is the call
/// itself. A `match` expression, built as a chain of `if`s, folds from the inside out. `chosen`
/// are the build's locals for such values, and `found` those of `get_row`, by their lifted names.
pub fn chosen_values(block: &mut Vec<Stmt>, chosen: &HashSet<String>, found: &HashSet<String>) {
    for s in block.iter_mut() {
        match s {
            Stmt::If { then, otherwise, .. } => {
                chosen_values(then, chosen, found);
                chosen_values(otherwise, chosen, found);
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => chosen_values(body, chosen, found),
            Stmt::Labelled { looped, .. } => {
                if let Stmt::While { body, .. } | Stmt::For { body, .. } = looped.as_mut() {
                    chosen_values(body, chosen, found);
                }
            }
            Stmt::Match { arms, otherwise, .. } => {
                arms.iter_mut().for_each(|(_, b)| chosen_values(b, chosen, found));
                if let Some(b) = otherwise {
                    chosen_values(b, chosen, found);
                }
            }
            _ => {}
        }
    }
    let mut k = 0;
    while k + 1 < block.len() {
        match fold_choice(block, k, chosen, found) {
            true => drop(block.remove(k)),
            false => k += 1,
        }
    }
}

/// Folds the choice at `block[k]` into the statement after it, when it is one.
fn fold_choice(block: &mut [Stmt], k: usize, chosen: &HashSet<String>, found: &HashSet<String>) -> bool {
    let Stmt::If { cond, then, otherwise, .. } = &block[k] else { return false };
    let (Some(local), Some(a)) = (set_alone(then), then.first().and_then(assigned)) else { return false };
    let (Some(other), Some(b)) = (set_alone(otherwise), otherwise.first().and_then(assigned)) else { return false };
    if local != other || !chosen.contains(local) {
        return false;
    }
    // Read once, first thing, in the next statement, and nowhere after it.
    if reads(&block[k + 1], local) != Some(1) || mentions_any(&block[k + 2..], local) {
        return false;
    }
    let value = match (&a.kind, &b.kind) {
        (ExprKind::Bool(true), ExprKind::Bool(false)) if found.contains(local) => cond.clone(),
        (ExprKind::Bool(false), ExprKind::Bool(true)) if found.contains(local) => e(ExprKind::Unary(UnaryOp::Not, Box::new(cond.clone()))),
        _ => e(ExprKind::If(Box::new(cond.clone()), Box::new(a.clone()), Box::new(b.clone()))),
    };
    let read = e(ExprKind::Name(local.to_string()));
    replace_stmt(&mut block[k + 1], &read, &value);
    true
}

/// The local a block sets and does nothing else, when it is one statement setting one.
fn set_alone(block: &[Stmt]) -> Option<&str> {
    match block {
        [Stmt::Assign { target: Expr { kind: ExprKind::Name(local), .. }, .. }] => Some(local),
        _ => None,
    }
}

fn assigned(s: &Stmt) -> Option<&Expr> {
    match s {
        Stmt::Assign { value, .. } => Some(value),
        _ => None,
    }
}

/// How many times a statement reads a local, when nothing it calls runs before the reads: the
/// choice it folds in runs where the local is read, and must run after nothing it ran after.
/// None when something does, or the statement sets the local, or reads it again each pass.
fn reads(s: &Stmt, local: &str) -> Option<usize> {
    if matches!(s, Stmt::While { .. } | Stmt::Count { .. } | Stmt::Labelled { .. }) {
        return None;
    }
    if let Stmt::Assign { target, .. } | Stmt::Compound { target, .. } = s {
        if mentions_expr(target, local) {
            return None;
        }
    }
    // The parts the statement runs before its blocks: a block's reads come after the choice.
    let mut head = match s {
        Stmt::If { cond, .. } => Stmt::Expr(cond.clone()),
        Stmt::Match { value, .. } => Stmt::Expr(value.clone()),
        Stmt::For { items, .. } => Stmt::Expr(items.clone()),
        other => other.clone(),
    };
    let mut count = 0;
    each_expr(&mut head, &mut |x: &mut Expr| count += usize::from(matches!(&x.kind, ExprKind::Name(n) if n == local)));
    if count != mentions_count(s, local) || runs_first(&head, local) {
        return None;
    }
    Some(count)
}

fn mentions_count(s: &Stmt, local: &str) -> usize {
    let mut s = s.clone();
    let mut count = 0;
    each_expr(&mut s, &mut |x: &mut Expr| count += usize::from(matches!(&x.kind, ExprKind::Name(n) if n == local)));
    count
}

/// Whether a call that doesn't take the local runs in a statement: it may run before the read.
/// A conversion only computes, and a call the local is passed to runs after it.
fn runs_first(head: &Stmt, local: &str) -> bool {
    fn calls_beside(x: &Expr, local: &str) -> bool {
        let pure = |name: &str| matches!(name, "float" | "int" | "string" | "name" | "text");
        match &x.kind {
            ExprKind::Call(name, args, _) => {
                let takes = args.iter().any(|a| mentions_expr(a, local));
                (!takes && !pure(name)) || args.iter().any(|a| calls_beside(a, local))
            }
            ExprKind::Method(object, _, args) => {
                let takes = mentions_expr(object, local) || args.iter().any(|a| mentions_expr(a, local));
                !takes || calls_beside(object, local) || args.iter().any(|a| calls_beside(a, local))
            }
            ExprKind::Unary(_, a) | ExprKind::Member(a, _) | ExprKind::Named(_, a) => calls_beside(a, local),
            ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => calls_beside(a, local) || calls_beside(b, local),
            ExprKind::ArrayLiteral(items) => items.iter().any(|a| calls_beside(a, local)),
            ExprKind::Make(_, fields) => fields.iter().any(|(_, v)| calls_beside(v, local)),
            ExprKind::If(..) | ExprKind::Match(..) | ExprKind::MapLiteral(_) => true,
            _ => false,
        }
    }
    match head {
        Stmt::Let { value: Some(value), .. } | Stmt::Expr(value) | Stmt::Return { value: Some(value), .. } => calls_beside(value, local),
        Stmt::Let { value: None, .. } => false,
        Stmt::Assign { target, value, .. } | Stmt::Compound { target, value, .. } => calls_beside(target, local) || calls_beside(value, local),
        _ => true,
    }
}

/// Whether a local is one of the build's `for` indices, or a waiting handler's variable that holds
/// one.
pub fn is_index(cooked: &str) -> bool {
    Local::of(cooked).or_else(|| Local::trailing(cooked)) == Some(Local::Index) || built::counted(cooked).is_some()
}

/// Reads each row `get_row` sets a local of the build's to, then the source's own local from it
/// where the row is found, straight into the source's local: `if get_row(t, n, row2) { row = row2
/// ... }` is `if get_row(t, n, row) { ... }`. `temps` are the locals the compiler named.
pub fn row_reads(body: &mut Vec<Stmt>, temps: &HashSet<String>) {
    let mut tried = HashSet::new();
    loop {
        let mut next = body.clone();
        let Some(temp) = row_first(&mut next, temps, &tried) else { return };
        if !super::emit::mentions_any(&next, &temp) {
            *body = next;
        }
        tried.insert(temp);
    }
}

/// The local a copy sets from `temp`, when a statement is `local = temp`.
fn copy_of(s: Option<&Stmt>, temp: &str) -> Option<String> {
    match s? {
        Stmt::Assign { target: Expr { kind: ExprKind::Name(local), .. }, value: Expr { kind: ExprKind::Name(from), .. }, .. } if from == temp => Some(local.clone()),
        _ => None,
    }
}

/// Whether a block never goes on to what follows it.
fn leaves(block: &[Stmt]) -> bool {
    match block.last() {
        Some(Stmt::Return { .. } | Stmt::Break { .. } | Stmt::Continue { .. }) => true,
        Some(Stmt::If { then, otherwise, .. }) => leaves(then) && leaves(otherwise),
        _ => false,
    }
}

fn row_first(block: &mut Vec<Stmt>, temps: &HashSet<String>, tried: &HashSet<String>) -> Option<String> {
    for k in 0..block.len() {
        if let Stmt::If { cond, then, otherwise, .. } = &block[k] {
            let (call, negated) = match &cond.kind {
                ExprKind::Unary(UnaryOp::Not, inner) => (inner.as_ref(), true),
                _ => (cond, false),
            };
            if let ExprKind::Call(name, args, false) = &call.kind {
                if let (true, [_, _, Expr { kind: ExprKind::Name(temp), .. }]) = (name == "get_row", args.as_slice()) {
                    if temps.contains(temp) && !tried.contains(temp) {
                        let temp = temp.clone();
                        // Where the row is found: the then block, or for `!get_row`, the else
                        // block, or what follows an if whose then block never goes on.
                        let found = match (negated, otherwise.is_empty() && leaves(then)) {
                            (false, _) => copy_of(then.first(), &temp).map(|l| (l, 0)),
                            (true, false) => copy_of(otherwise.first(), &temp).map(|l| (l, 1)),
                            (true, true) => copy_of(block.get(k + 1), &temp).map(|l| (l, 2)),
                        };
                        if let Some((local, at)) = found {
                            let Stmt::If { cond, then, otherwise, .. } = &mut block[k] else { unreachable!() };
                            let row = match &mut cond.kind {
                                ExprKind::Unary(_, inner) => inner.as_mut(),
                                _ => cond,
                            };
                            if let ExprKind::Call(_, args, _) = &mut row.kind {
                                args[2] = e(ExprKind::Name(local));
                            }
                            match at {
                                0 => drop(then.remove(0)),
                                1 => drop(otherwise.remove(0)),
                                _ => drop(block.remove(k + 1)),
                            }
                            return Some(temp);
                        }
                    }
                }
            }
        }
        let found = match &mut block[k] {
            Stmt::If { then, otherwise, .. } => row_first(then, temps, tried).or_else(|| row_first(otherwise, temps, tried)),
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => row_first(body, temps, tried),
            Stmt::Labelled { looped, .. } => match looped.as_mut() {
                Stmt::While { body, .. } | Stmt::For { body, .. } => row_first(body, temps, tried),
                _ => None,
            },
            Stmt::Match { arms, otherwise, .. } => {
                let mut found = None;
                for (_, b) in arms.iter_mut() {
                    found = row_first(b, temps, tried);
                    if found.is_some() {
                        break;
                    }
                }
                found.or_else(|| otherwise.as_mut().and_then(|b| row_first(b, temps, tried)))
            }
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// The build's `for` at `block[k]`, written back as `for item[, index] in items`, where `indices`
/// are the build's indices by the names the body reads them by: a Blueprint's own loop of the
/// same shape may walk a set or a map.
pub(super) fn for_loop(block: &mut Vec<Stmt>, k: usize, indices: &HashSet<String>, tried: &HashSet<String>, item: &str) -> Option<Converted> {
    let Stmt::While { cond, body, .. } = &block[k] else { return None };
    let ExprKind::Binary(BinaryOp::Lt, index, length) = &cond.kind else { return None };
    let ExprKind::Name(index) = &index.kind else { return None };
    let ExprKind::Method(items, method, args) = &length.kind else { return None };
    if method != "Length" || !args.is_empty() || body.is_empty() {
        return None;
    }
    let (index, items) = (index.clone(), (**items).clone());
    if !steps(body.last()?, &index) || tried.contains(&index) || !indices.contains(&index) {
        return None;
    }
    let inner = &body[..body.len() - 1];
    if mentions_expr(&items, &index) || sets(inner, &index) || continues(inner) {
        return None;
    }
    // The index starts at 0 before the loop, with nothing that uses it in between.
    let before = (0..k).rev().find(|&i| mentions(&block[i], &index))?;
    match assigns(&block[before]) {
        Some((n, first)) if n == index && matches!(first.kind, ExprKind::Int(0)) => {}
        _ => return None,
    }
    let mut inner = inner.to_vec();
    let at = e(ExprKind::Index(Box::new(items.clone()), Box::new(e(ExprKind::Name(index.clone())))));
    for s in &mut inner {
        replace_stmt(s, &at, &e(ExprKind::Name(item.to_string())));
    }
    let mut names = vec![item.to_string()];
    if inner.iter().any(|s| mentions(s, &index)) {
        names.push(index.clone());
    }
    block[k] = Stmt::For { names, items, body: inner, span: Span::default() };
    block.remove(before);
    Some(Converted { counter: index, index: None })
}

/// A function's statements with each call through an interface value that a Message node made
/// read back as the call, as loom writes it, `value.Function(args)`. Loom's build calls through
/// an interface value with a Message node on the value turned into an object, which the compiler
/// expands into a cast of the object back to the interface, the call through the cast when it
/// succeeds, and otherwise each output set to its zero and a jump back to after the call. The
/// cast, the test and the failure's statements are left as nothing at their offsets, so every
/// jump still lands where it did, and the call is made through the value itself.
pub fn message_calls(code: &[loom_cooked::Statement]) -> Vec<loom_cooked::Statement> {
    let mut out = code.to_vec();
    let mut i = 0;
    while i + 4 < out.len() {
        if let Some(gone) = message_at(&out, i) {
            for k in gone.cleared {
                out[k].expr = Cooked::Nothing;
            }
            if let Some(through) = context_through(&mut out[gone.call].expr) {
                *through = gone.value;
            }
        }
        i += 1;
    }
    out
}

struct Message {
    /// The statements that become nothing.
    cleared: Vec<usize>,
    /// The statement that makes the call through the cast.
    call: usize,
    /// The interface value the object was made from.
    value: Cooked,
}

fn local_of(v: &Cooked) -> Option<&str> {
    match v {
        Cooked::Local { variable } => Some(&variable.name),
        _ => None,
    }
}

fn next_stmt(code: &[loom_cooked::Statement], from: usize) -> Option<usize> {
    ((from + 1)..code.len()).find(|&k| !matches!(code[k].expr, Cooked::Nothing))
}

fn message_at(code: &[loom_cooked::Statement], i: usize) -> Option<Message> {
    // object = Conv_InterfaceToObject(value)
    let Cooked::Let { variable, value: conv } = &code[i].expr else { return None };
    let object = local_of(variable)?;
    let Cooked::Call { function, args } = conv.as_ref() else { return None };
    if function != "/Script/Engine.KismetSystemLibrary:Conv_InterfaceToObject" {
        return None;
    }
    let [value] = args.as_slice() else { return None };
    // cast = object as the interface
    let i1 = next_stmt(code, i)?;
    let Cooked::Let { variable, value: to } = &code[i1].expr else { return None };
    let cast = local_of(variable)?;
    let Cooked::ObjectToInterface { value: from, .. } = to.as_ref() else { return None };
    if local_of(from) != Some(object) {
        return None;
    }
    // success = the cast is valid
    let i2 = next_stmt(code, i1)?;
    let Cooked::Let { variable, value: test } = &code[i2].expr else { return None };
    let success = local_of(variable)?;
    let Cooked::Cast { conversion: loom_cooked::Conversion::InterfaceToBool, value: tested } = test.as_ref() else { return None };
    if local_of(tested) != Some(cast) {
        return None;
    }
    let i3 = next_stmt(code, i2)?;
    let Cooked::JumpIfNot { condition, to: failed } = &code[i3].expr else { return None };
    if local_of(condition) != Some(success) {
        return None;
    }
    let into = |k: usize| code.iter().enumerate().any(|(j, s)| j != i3 && matches!(s.expr, Cooked::Jump { to } | Cooked::JumpIfNot { to, .. } | Cooked::PushExecutionFlow { to } if to == code[k].at));
    // A call with no outputs has no failure of its own: the test jumps past the call, to the
    // statement after it.
    if let Some(i4) = next_stmt(code, i3) {
        let after_call = next_stmt(code, i4);
        if (code.get(i4 + 1).is_some_and(|after| after.at == *failed) || after_call.is_some_and(|k| code[k].at == *failed))
            && through(&code[i4].expr, cast)
            && !read_elsewhere(code, cast, &[i2, i4])
            && !read_elsewhere(code, object, &[i1])
            && !read_elsewhere(code, success, &[i3])
            && !(i1..=i4).any(into)
        {
            return Some(Message { cleared: vec![i, i1, i2, i3], call: i4, value: value.clone() });
        }
    }
    // The failure: outputs set, then a jump back to after the call, reached only by the test.
    let f = code.iter().position(|s| s.at == *failed)?;
    if f == 0 || !matches!(code[f - 1].expr, Cooked::Jump { .. } | Cooked::Return | Cooked::EndOfScript) {
        return None;
    }
    let mut end = f;
    while matches!(code.get(end)?.expr, Cooked::Let { .. } | Cooked::Nothing) {
        end += 1;
    }
    let Cooked::Jump { to: resume } = code[end].expr else { return None };
    let after = code.iter().position(|s| s.at == resume)?;
    // The call is the statement just before where the failure resumes, and the only one that reads
    // the cast but its test. Nothing else reads the object or the test, or jumps into what goes.
    // The call may have its value copied into locals of the build's own before the failure
    // resumes, as a call whose value a variable takes, and the failure then sets those.
    // The call is the first statement through the cast after the test, which may first set the
    // locals the call takes, as an argument converted to the parameter's type.
    let call = (i3 + 1..after).find(|&k| through(&code[k].expr, cast))?;
    let arg = |s: &Cooked| matches!(s, Cooked::Nothing) || matches!(s, Cooked::Let { variable, .. } if local_of(variable).is_some_and(|a| reads_local(&code[call].expr, a)));
    if !code[i3 + 1..call].iter().all(|s| arg(&s.expr)) {
        return None;
    }
    let mut copies = Vec::new();
    for s in &code[call + 1..after] {
        match &s.expr {
            Cooked::Nothing => {}
            Cooked::Let { variable, value } if local_of(value).is_some_and(|v| reads_local(&code[call].expr, v)) => {
                copies.push(local_of(variable)?);
            }
            _ => return None,
        }
    }
    // The failure sets only the call's outputs, or the locals they are copied into.
    let output = |s: &Cooked| matches!(s, Cooked::Nothing) || matches!(s, Cooked::Let { variable, .. } if local_of(variable).is_some_and(|o| reads_local(&code[call].expr, o) || copies.contains(&o)));
    if !code[f..end].iter().all(|s| output(&s.expr)) {
        return None;
    }
    if !through(&code[call].expr, cast) || read_elsewhere(code, cast, &[i2, call]) || read_elsewhere(code, object, &[i1]) || read_elsewhere(code, success, &[i3]) {
        return None;
    }
    let jumps_to = |at: u32| {
        code.iter().enumerate().any(|(k, s)| k != i3 && matches!(s.expr, Cooked::Jump { to } | Cooked::JumpIfNot { to, .. } | Cooked::PushExecutionFlow { to } if to == at))
    };
    if jumps_to(*failed) || (i1..=i3).any(|k| jumps_to(code[k].at)) || (f + 1..=end).any(|k| jumps_to(code[k].at)) {
        return None;
    }
    let mut cleared = vec![i, i1, i2, i3];
    cleared.extend(f..=end);
    Some(Message { cleared, call, value: value.clone() })
}

/// Whether a statement other than those `allowed` reads a local. Setting it is not reading it.
fn read_elsewhere(code: &[loom_cooked::Statement], local: &str, allowed: &[usize]) -> bool {
    code.iter().enumerate().filter(|(k, _)| !allowed.contains(k)).any(|(_, s)| match &s.expr {
        Cooked::Let { variable, value } => (local_of(variable) != Some(local) && reads_local(variable, local)) || reads_local(value, local),
        other => reads_local(other, local),
    })
}

fn reads_local(v: &Cooked, local: &str) -> bool {
    local_of(v) == Some(local) || super::bytecode::children(v).into_iter().any(|c| reads_local(c, local))
}

/// The call made through the cast: `cast.F(...)` on its own or assigned.
fn context_through<'v>(s: &'v mut Cooked) -> Option<&'v mut Cooked> {
    let context = match s {
        Cooked::Let { value, .. } => value.as_mut(),
        other => other,
    };
    let Cooked::Context { object, .. } = context else { return None };
    let Cooked::InterfaceContext { value } = object.as_mut() else { return None };
    Some(value.as_mut())
}

fn through(s: &Cooked, cast: &str) -> bool {
    let mut s = s.clone();
    context_through(&mut s).is_some_and(|v| local_of(v) == Some(cast))
}
