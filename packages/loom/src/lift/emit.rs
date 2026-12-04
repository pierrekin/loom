//! Structured code to loom statements: the compiler's temporaries that hold a pure node's value
//! folded back into the expressions that read them, delegates bound as loom binds them, and each
//! remaining local declared where loom can see it.

use std::collections::{HashMap, HashSet};

use anyhow::Result;

use super::bytecode::Lx;
use super::code::Flow;
use crate::syntax::{BinaryOp, Expr, ExprKind, Span, Stmt, TypeName, UnaryOp};

fn e(kind: ExprKind) -> Expr {
    Expr { kind, span: Span::default() }
}

/// How the body being emitted ends a `return`.
#[derive(Clone)]
pub enum Returns {
    /// A plain `return`.
    Plain,
    /// `return <local>`: a function whose only output is written as its return value, held in
    /// this local until then.
    Value(String),
}

pub struct Emitter {
    /// Locals whose every assignment is a pure value, which are read where they are used rather
    /// than declared.
    pub inline: HashSet<String>,
    /// Names written as other names: an event graph's copy of an event's parameter is the
    /// parameter.
    pub renames: HashMap<String, String>,
    pub returns: Returns,
    delegates: HashMap<String, (Expr, String)>,
    /// The loops around the code being emitted, outermost first, each with its label once a
    /// break or a continue from inside a loop within it has needed one.
    loops: Vec<Option<String>>,
}

impl Emitter {
    pub fn new(inline: HashSet<String>, renames: HashMap<String, String>, returns: Returns) -> Self {
        Emitter { inline, renames, returns, delegates: HashMap::new(), loops: Vec::new() }
    }

    pub fn body(&mut self, flows: &[Flow<Vec<Lx>, Expr>]) -> Result<Vec<Stmt>> {
        let mut body = self.block(flows, &HashMap::new())?;
        if let Returns::Value(local) = &self.returns {
            if !ends(&body) {
                body.push(Stmt::Return { value: Some(e(ExprKind::Name(local.clone()))), span: Span::default() });
            }
        }
        Ok(body)
    }

    fn block(&mut self, flows: &[Flow<Vec<Lx>, Expr>], outer: &HashMap<String, Expr>) -> Result<Vec<Stmt>> {
        let mut pending = outer.clone();
        let mut out = Vec::new();
        for flow in flows {
            match flow {
                Flow::Stmt { stmt, .. } | Flow::Wait { call: stmt, .. } => {
                    for lx in stmt {
                        self.lx(lx, &mut pending, &mut out)?;
                    }
                }
                Flow::If { cond, then, otherwise } => {
                    let cond = self.subst(cond, &pending);
                    let then = self.block(then, &pending)?;
                    let otherwise = self.block(otherwise, &pending)?;
                    match (then.is_empty(), otherwise.is_empty()) {
                        (true, true) => {}
                        (true, false) => out.push(Stmt::If { cond: not(cond), then: otherwise, otherwise: Vec::new(), span: Span::default() }),
                        _ => out.push(Stmt::If { cond, then, otherwise, span: Span::default() }),
                    }
                }
                Flow::Loop { body } => {
                    self.loops.push(None);
                    let body = self.block(body, &pending);
                    let label = self.loops.pop().expect("the loop pushed above");
                    let mut body = body?;
                    // A loop that tests first and leaves when the test fails is a while.
                    let cond = match body.first() {
                        Some(Stmt::If { cond, then, otherwise, .. }) if then.is_empty() && matches!(otherwise.as_slice(), [Stmt::Break { label: None, .. }]) => Some(cond.clone()),
                        Some(Stmt::If { cond, then, otherwise, .. }) if otherwise.is_empty() && matches!(then.as_slice(), [Stmt::Break { label: None, .. }]) => Some(not(cond.clone())),
                        _ => None,
                    };
                    let cond = match cond {
                        Some(c) => {
                            body.remove(0);
                            c
                        }
                        None => e(ExprKind::Bool(true)),
                    };
                    let looped = Stmt::While { cond, body, span: Span::default() };
                    out.push(match label {
                        Some(label) => Stmt::Labelled { label, looped: Box::new(looped), span: Span::default() },
                        None => looped,
                    });
                }
                Flow::Break(outward) => out.push(Stmt::Break { label: self.label(*outward), span: Span::default() }),
                Flow::Continue(outward) => out.push(Stmt::Continue { label: self.label(*outward), span: Span::default() }),
                Flow::Return => {
                    let value = match &self.returns {
                        Returns::Plain => None,
                        Returns::Value(local) => Some(e(ExprKind::Name(local.clone()))),
                    };
                    out.push(Stmt::Return { value, span: Span::default() });
                }
            }
        }
        Ok(out)
    }

    /// The label of the loop a break or a continue names, that many loops out from the innermost,
    /// which only a loop past the innermost needs. A loop is labelled by how deep it is, `loop1`
    /// the outermost.
    fn label(&mut self, outward: usize) -> Option<String> {
        if outward == 0 {
            return None;
        }
        let level = self.loops.len().checked_sub(outward + 1).expect("the structurer names only loops around the code");
        Some(self.loops[level].get_or_insert_with(|| format!("loop{}", level + 1)).clone())
    }

    fn lx(&mut self, lx: &Lx, pending: &mut HashMap<String, Expr>, out: &mut Vec<Stmt>) -> Result<()> {
        match lx {
            Lx::Assign { target, value, pure } => {
                let value = self.subst(value, pending);
                if let ExprKind::Name(n) = &target.kind {
                    let n = self.renamed(n);
                    // A variable set to itself, as an out parameter is from the local loom's build
                    // held it in, which are one here.
                    if matches!(&value.kind, ExprKind::Name(m) if *m == n) {
                        return Ok(());
                    }
                    if *pure && self.inline.contains(&n) {
                        pending.insert(n, value);
                        return Ok(());
                    }
                    pending.remove(&n);
                    out.push(Stmt::Assign { target: e(ExprKind::Name(n)), value, span: Span::default() });
                    return Ok(());
                }
                let target = self.subst(target, pending);
                out.push(Stmt::Assign { target, value, span: Span::default() });
            }
            Lx::Record { name, call } => {
                out.push(Stmt::Let { name: name.clone(), ty: None, value: Some(self.subst(call, pending)), span: Span::default() });
            }
            Lx::Do(call) => out.push(Stmt::Expr(self.subst(call, pending))),
            Lx::Comment(text) => out.push(Stmt::Comment(text.clone())),
            Lx::Bind { var, object, function } => {
                self.delegates.insert(self.renamed(var), (self.subst(object, pending), function.clone()));
            }
            Lx::Delegate { dispatcher, var, method } => {
                let Some((object, function)) = self.delegates.get(&self.renamed(var)).cloned() else {
                    unexpected!("a delegate given to a dispatcher's {method} before it was bound");
                };
                // Another object's function is named through the object, as a source binds one.
                let function = match &object.kind {
                    ExprKind::Name(n) if n == "self" => e(ExprKind::Name(function)),
                    _ => e(ExprKind::Member(Box::new(object), function)),
                };
                let dispatcher = self.subst(dispatcher, pending);
                let bind = ExprKind::Method(Box::new(dispatcher), (*method).into(), vec![function]);
                out.push(Stmt::Expr(e(bind)));
            }
        }
        Ok(())
    }

    fn renamed(&self, n: &str) -> String {
        self.renames.get(n).cloned().unwrap_or_else(|| n.to_string())
    }

    /// The expression with each name renamed, and each pending local replaced by its value.
    fn subst(&self, x: &Expr, pending: &HashMap<String, Expr>) -> Expr {
        let s = |y: &Expr| Box::new(self.subst(y, pending));
        let all = |ys: &[Expr]| ys.iter().map(|y| self.subst(y, pending)).collect::<Vec<_>>();
        let kind = match &x.kind {
            ExprKind::Name(n) => {
                let n = self.renamed(n);
                if let Some(v) = pending.get(&n) {
                    return v.clone();
                }
                // A delegate variable bound to a function, passed on as a value, is the function,
                // as a source passes one.
                if let Some((object, function)) = self.delegates.get(&n) {
                    return match &object.kind {
                        ExprKind::Name(o) if o == "self" => e(ExprKind::Name(function.clone())),
                        _ => e(ExprKind::Member(Box::new(object.clone()), function.clone())),
                    };
                }
                ExprKind::Name(n)
            }
            ExprKind::Unary(UnaryOp::Not, a) => return not(*s(a)),
            ExprKind::Unary(op, a) => ExprKind::Unary(*op, s(a)),
            ExprKind::Binary(op, a, b) => ExprKind::Binary(*op, s(a), s(b)),
            ExprKind::Call(n, args, quoted) => ExprKind::Call(n.clone(), all(args), *quoted),
            ExprKind::Make(n, fields) => ExprKind::Make(n.clone(), fields.iter().map(|(f, v)| (f.clone(), self.subst(v, pending))).collect()),
            ExprKind::Named(n, v) => ExprKind::Named(n.clone(), s(v)),
            ExprKind::Index(a, i) => ExprKind::Index(s(a), s(i)),
            ExprKind::ArrayLiteral(items) => ExprKind::ArrayLiteral(all(items)),
            ExprKind::MapLiteral(entries) => ExprKind::MapLiteral(entries.iter().map(|(k, v)| (self.subst(k, pending), self.subst(v, pending))).collect()),
            ExprKind::Member(o, m) => ExprKind::Member(s(o), m.clone()),
            ExprKind::Method(o, m, args) => ExprKind::Method(s(o), m.clone(), all(args)),
            ExprKind::If(c, a, b) => ExprKind::If(s(c), s(a), s(b)),
            ExprKind::Match(v, arms, other) => ExprKind::Match(s(v), arms.iter().map(|(vs, a)| (all(vs), self.subst(a, pending))).collect(), s(other)),
            other => other.clone(),
        };
        Expr { kind, span: x.span }
    }
}

fn not(cond: Expr) -> Expr {
    match cond.kind {
        ExprKind::Unary(UnaryOp::Not, inner) => *inner,
        // Loom's build writes `a != b` on enums as the negation of `a == b`.
        ExprKind::Binary(BinaryOp::Eq, a, b) => e(ExprKind::Binary(BinaryOp::Ne, a, b)),
        // So a loop the compiler leaves when `a == b` fails runs `while a == b`, as it was written.
        ExprKind::Binary(BinaryOp::Ne, a, b) => e(ExprKind::Binary(BinaryOp::Eq, a, b)),
        _ => e(ExprKind::Unary(UnaryOp::Not, Box::new(cond))),
    }
}

/// Whether a body always ends in a return, so nothing can fall off its end.
fn ends(body: &[Stmt]) -> bool {
    match body.last() {
        Some(Stmt::Return { .. }) => true,
        Some(Stmt::If { then, otherwise, .. }) => ends(then) && !otherwise.is_empty() && ends(otherwise),
        _ => false,
    }
}

/// Turns each assignment of a call's value to one of `locals` that the body never reads, and each
/// record of a call's outputs that it never reads, into the call on its own, and drops an
/// assignment of a pure value that nothing reads. A record is kept once for each copy of the code
/// that makes it, so an unread one kept would be declared again.
pub fn drop_unread(body: &mut Vec<Stmt>, locals: &HashSet<String>) {
    let mut names: Vec<String> = locals.iter().cloned().collect();
    records(body, &mut names);
    let mut unread = Vec::new();
    for name in names {
        if !reads_any(body, &name) && !unread.contains(&name) {
            unread.push(name);
        }
    }
    strip(body, &unread);
}

fn strip(body: &mut Vec<Stmt>, unread: &[String]) {
    let mut out = Vec::new();
    for s in body.drain(..) {
        match s {
            Stmt::Assign { target, value, span } => match &target.kind {
                ExprKind::Name(n) if unread.contains(n) => {
                    if matches!(value.kind, ExprKind::Call(..) | ExprKind::Method(..)) {
                        out.push(Stmt::Expr(value));
                    }
                }
                _ => out.push(Stmt::Assign { target, value, span }),
            },
            Stmt::Let { name, value, .. } if unread.contains(&name) => {
                if let Some(value) = value.filter(|v| matches!(v.kind, ExprKind::Call(..) | ExprKind::Method(..))) {
                    out.push(Stmt::Expr(value));
                }
            }
            Stmt::If { cond, mut then, mut otherwise, span } => {
                strip(&mut then, unread);
                strip(&mut otherwise, unread);
                out.push(Stmt::If { cond, then, otherwise, span });
            }
            Stmt::While { cond, mut body, span } => {
                strip(&mut body, unread);
                out.push(Stmt::While { cond, body, span });
            }
            Stmt::For { names, items, mut body, span } => {
                strip(&mut body, unread);
                out.push(Stmt::For { names, items, body, span });
            }
            Stmt::Labelled { label, looped, span } => {
                let mut inner = vec![*looped];
                strip(&mut inner, unread);
                let looped = Box::new(inner.pop().expect("a loop is never stripped"));
                out.push(Stmt::Labelled { label, looped, span });
            }
            other => out.push(other),
        }
    }
    *body = out;
}

/// Whether the body reads a name anywhere: in any expression other than as the whole target of
/// an assignment.
fn reads_any(body: &[Stmt], name: &str) -> bool {
    body.iter().any(|s| match s {
        Stmt::Assign { target, value, .. } => {
            mentions_expr(value, name) || (!matches!(&target.kind, ExprKind::Name(n) if n == name) && mentions_expr(target, name))
        }
        Stmt::If { cond, then, otherwise, .. } => mentions_expr(cond, name) || reads_any(then, name) || reads_any(otherwise, name),
        Stmt::While { cond, body, .. } => mentions_expr(cond, name) || reads_any(body, name),
        Stmt::For { items, body, .. } => mentions_expr(items, name) || reads_any(body, name),
        Stmt::Labelled { looped, .. } => reads_any(std::slice::from_ref(looped), name),
        // Declaring a name is not reading it.
        Stmt::Let { value, .. } => value.as_ref().is_some_and(|v| mentions_expr(v, name)),
        other => mentions(other, name),
    })
}

/// Whether a body sets anything that isn't its own: a variable other than `own`, the function's
/// parameters and outputs, and the locals and loop names it declares anywhere in it. The
/// compiler refuses this in a `pure fn`.
pub fn assigns_outside(body: &[Stmt], own: &HashSet<String>) -> bool {
    fn declared(body: &[Stmt], out: &mut HashSet<String>) {
        for s in body {
            match s {
                Stmt::Let { name, .. } => {
                    out.insert(name.clone());
                }
                Stmt::For { names, body, .. } => {
                    out.extend(names.iter().cloned());
                    declared(body, out);
                }
                Stmt::Count { name, body, .. } => {
                    out.insert(name.clone());
                    declared(body, out);
                }
                Stmt::While { body, .. } => declared(body, out),
                Stmt::Labelled { looped, .. } => declared(std::slice::from_ref(looped), out),
                Stmt::If { then, otherwise, .. } => {
                    declared(then, out);
                    declared(otherwise, out);
                }
                Stmt::Match { arms, otherwise, .. } => {
                    arms.iter().for_each(|(_, b)| declared(b, out));
                    if let Some(b) = otherwise {
                        declared(b, out);
                    }
                }
                _ => {}
            }
        }
    }
    fn sets(body: &[Stmt], own: &HashSet<String>) -> bool {
        body.iter().any(|s| match s {
            Stmt::Assign { target, .. } | Stmt::Compound { target, .. } => !root_name(target).is_some_and(|n| own.contains(n)),
            Stmt::For { body, .. } | Stmt::Count { body, .. } | Stmt::While { body, .. } => sets(body, own),
            Stmt::Labelled { looped, .. } => sets(std::slice::from_ref(looped), own),
            Stmt::If { then, otherwise, .. } => sets(then, own) || sets(otherwise, own),
            Stmt::Match { arms, otherwise, .. } => arms.iter().any(|(_, b)| sets(b, own)) || otherwise.as_ref().is_some_and(|b| sets(b, own)),
            _ => false,
        })
    }
    let mut own = own.clone();
    declared(body, &mut own);
    sets(body, &own)
}

/// The names of the records the body keeps a call's outputs in, `let r = Call(..)`, anywhere in
/// it.
fn records(body: &[Stmt], out: &mut Vec<String>) {
    for s in body {
        match s {
            Stmt::Let { name, value: Some(value), .. } if matches!(value.kind, ExprKind::Call(..) | ExprKind::Method(..)) => out.push(name.clone()),
            Stmt::If { then, otherwise, .. } => {
                records(then, out);
                records(otherwise, out);
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } => records(body, out),
            Stmt::Labelled { looped, .. } => records(std::slice::from_ref(looped), out),
            _ => {}
        }
    }
}

/// Declares each of `locals` that the body uses: as `let name = value` where the local is first
/// set by an assignment that every later use comes after, in the innermost block that holds
/// every use, else at the top of the body, set to its zero, or with no value when it is in
/// `unset`, which the original never sets before it is used. A local in `copies` is passed where
/// it may be changed, so a `let` of it that reads a place copies it, with its type written.
pub fn declare(body: &mut Vec<Stmt>, locals: &[(String, TypeName, Expr)], copies: &HashSet<String>, unset: &HashSet<String>) {
    let mut top: Vec<Stmt> = Vec::new();
    for (name, ty, zero) in locals {
        // A name a `for` binds is its own, declared by the `for`.
        if !mentions_any(body, name) || binds(body, name) {
            continue;
        }
        if !let_in_place(body, name, ty, copies.contains(name)) {
            let value = (!unset.contains(name)).then(|| zero.clone());
            top.push(Stmt::Let { name: name.clone(), ty: Some(ty.clone()), value, span: Span::default() });
        }
    }
    // In the order the body first uses them, which says more than the order of their names.
    let declared: HashSet<String> = top.iter().filter_map(|s| if let Stmt::Let { name, .. } = s { Some(name.clone()) } else { None }).collect();
    let mut order = Vec::new();
    first_uses(body, &declared, &mut order);
    let first = |s: &Stmt| match s {
        Stmt::Let { name, .. } => order.iter().position(|n| n == name).unwrap_or(usize::MAX),
        _ => usize::MAX,
    };
    top.sort_by_key(first);
    top.append(body);
    *body = top;
}

/// Turns the first assignment to a local into its `let`, when that is sound: the assignment is a
/// statement of the innermost block that holds every use, and comes before every other use.
fn let_in_place(block: &mut Vec<Stmt>, name: &str, ty: &TypeName, copy: bool) -> bool {
    let users: Vec<usize> = block.iter().enumerate().filter(|(_, s)| mentions(s, name)).map(|(i, _)| i).collect();
    let Some(&first) = users.first() else { return false };
    if users.len() == 1 {
        // Every use is inside this one statement: look in its blocks, unless it is a loop, whose
        // body runs again with the value of the pass before.
        match &mut block[first] {
            // A condition that reads the local reads it before either branch sets it.
            Stmt::If { cond, .. } if mentions_expr(cond, name) => return false,
            Stmt::If { then, otherwise, .. } => {
                let in_then = then.iter().any(|s| mentions(s, name));
                let in_else = otherwise.iter().any(|s| mentions(s, name));
                return match (in_then, in_else) {
                    (true, false) => let_in_place(then, name, ty, copy),
                    (false, true) => let_in_place(otherwise, name, ty, copy),
                    _ => false,
                };
            }
            Stmt::Assign { .. } => {}
            _ => return false,
        }
    }
    let Stmt::Assign { target, value, .. } = &block[first] else { return false };
    if !matches!(&target.kind, ExprKind::Name(n) if n == name) || mentions_expr(value, name) {
        return false;
    }
    // A value that says nothing of its type needs the type written, and so does one the local is
    // set to again later, whose value may be of another class than the first's.
    let needs_type = matches!(value.kind, ExprKind::Null | ExprKind::EmptyArray | ExprKind::ArrayLiteral(_) | ExprKind::MapLiteral(_) | ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Str(_))
        || (copy && matches!(value.kind, ExprKind::Name(_) | ExprKind::Member(..) | ExprKind::Index(..)))
        || block[first + 1..].iter().any(|s| sets_whole(s, name));
    let value = value.clone();
    block[first] = Stmt::Let { name: name.to_string(), ty: needs_type.then(|| ty.clone()), value: Some(value), span: Span::default() };
    true
}

/// Whether a statement, or one in its blocks, sets the whole of a local.
fn sets_whole(s: &Stmt, name: &str) -> bool {
    let any = |b: &[Stmt]| b.iter().any(|s| sets_whole(s, name));
    match s {
        Stmt::Assign { target, .. } => matches!(&target.kind, ExprKind::Name(n) if n == name),
        Stmt::If { then, otherwise, .. } => any(then) || any(otherwise),
        Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => any(body),
        Stmt::Labelled { looped, .. } => sets_whole(looped, name),
        Stmt::Match { arms, otherwise, .. } => arms.iter().any(|(_, b)| any(b)) || otherwise.as_deref().is_some_and(any),
        _ => false,
    }
}

/// Whether a `for` in the body binds a name.
fn binds(body: &[Stmt], name: &str) -> bool {
    body.iter().any(|s| match s {
        Stmt::For { names, body, .. } => names.iter().any(|n| n == name) || binds(body, name),
        Stmt::Count { name: n, body, .. } => n == name || binds(body, name),
        Stmt::While { body, .. } => binds(body, name),
        Stmt::If { then, otherwise, .. } => binds(then, name) || binds(otherwise, name),
        Stmt::Labelled { looped, .. } => binds(std::slice::from_ref(looped), name),
        Stmt::Match { arms, otherwise, .. } => arms.iter().any(|(_, b)| binds(b, name)) || otherwise.as_ref().is_some_and(|b| binds(b, name)),
        _ => false,
    })
}

/// Merges each copy of one of `temps` into the local it is copied to: `t = value` then `local = t`
/// is `local = value`, and a call that gives `t` as an output gives `local`, where nothing else
/// uses `t`. Loom's build holds a value in a compiler's local, then sets the source's own local
/// from it.
///
/// A temporary that nothing sets holds its zero, `zeros`, as loom's build leaves one that stands
/// for an empty map: `local = t` is then `local = {}`.
///
/// The local is set where the temporary was, which is earlier when statements come between. Only
/// the names in `spread` may be, being a function's own locals, which nothing else can read in
/// the meantime; any other is merged only from right before the copy.
pub fn merge_copies(body: &mut Vec<Stmt>, temps: &HashSet<String>, zeros: &HashMap<String, Expr>, spread: &HashSet<String>) {
    let mut tried = HashSet::new();
    loop {
        let mut next = body.clone();
        let Some(temp) = merge_first(&mut next, temps, zeros, spread, &tried) else { return };
        if !mentions_any(&next, &temp) {
            *body = next;
        }
        tried.insert(temp);
    }
}

/// Merges the first copy, in the body or any block inside it, whose temporary is not in `tried`,
/// and gives the temporary.
fn merge_first(block: &mut Vec<Stmt>, temps: &HashSet<String>, zeros: &HashMap<String, Expr>, spread: &HashSet<String>, tried: &HashSet<String>) -> Option<String> {
    for k in 0..block.len() {
        let copy = match &block[k] {
            Stmt::Assign { target: Expr { kind: ExprKind::Name(local), .. }, value: Expr { kind: ExprKind::Name(temp), .. }, .. }
            | Stmt::Let { name: local, value: Some(Expr { kind: ExprKind::Name(temp), .. }), .. }
                if temps.contains(temp) && !tried.contains(temp) && local != temp =>
            {
                Some((local.clone(), temp.clone()))
            }
            _ => None,
        };
        if let Some((local, temp)) = copy {
            // Where the temporary is first used in this block, which must set all of it: a local
            // set a field at a time keeps the fields that are not set.
            let whole = |s: &Stmt| match s {
                Stmt::Assign { target: Expr { kind: ExprKind::Name(n), .. }, value, .. } | Stmt::Let { name: n, value: Some(value), .. } => *n == temp && !mentions_expr(value, &temp),
                _ => false,
            };
            // What sets it last, before the copy; the compiler empties an out argument's local
            // before the call, which sets it again, so a set to a value written out before that
            // is never read and goes.
            let uses: Vec<usize> = (0..k).filter(|&i| mentions(&block[i], &temp)).collect();
            let dead = |i: &usize| matches!(&block[*i], Stmt::Assign { target: Expr { kind: ExprKind::Name(n), .. }, value, .. } if *n == temp && constant(value));
            let last = uses.iter().rev().find(|&&i| whole(&block[i])).copied();
            let earlier_dead = last.is_some_and(|last| uses.iter().filter(|&&i| i < last).all(dead));
            match uses.first().copied() {
                Some(_) if earlier_dead => {
                    let last = last.expect("checked");
                    if (last + 1 == k || spread.contains(&local)) && !block[last..k].iter().any(|s| mentions(s, &local)) {
                        let (from, to) = (e(ExprKind::Name(temp.clone())), e(ExprKind::Name(local.clone())));
                        for s in &mut block[last..k] {
                            rename_stmt(s, &from, &to, &temp, &local);
                        }
                        block.remove(k);
                        for i in uses.into_iter().filter(|&i| i < last).rev() {
                            block.remove(i);
                        }
                        return Some(temp);
                    }
                }
                Some(_) => {}
                None => {
                    if let Some(zero) = zeros.get(&temp) {
                        match &mut block[k] {
                            Stmt::Assign { value, .. } | Stmt::Let { value: Some(value), .. } => *value = zero.clone(),
                            _ => unreachable!("a copy sets a name"),
                        }
                        return Some(temp);
                    }
                }
            }
        }
        let found = match &mut block[k] {
            Stmt::If { then, otherwise, .. } => merge_first(then, temps, zeros, spread, tried).or_else(|| merge_first(otherwise, temps, zeros, spread, tried)),
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => merge_first(body, temps, zeros, spread, tried),
            Stmt::Labelled { looped, .. } => match looped.as_mut() {
                Stmt::While { body, .. } | Stmt::For { body, .. } => merge_first(body, temps, zeros, spread, tried),
                _ => None,
            },
            Stmt::Match { arms, otherwise, .. } => {
                let mut found = None;
                for (_, b) in arms.iter_mut() {
                    found = merge_first(b, temps, zeros, spread, tried);
                    if found.is_some() {
                        break;
                    }
                }
                found.or_else(|| otherwise.as_mut().and_then(|b| merge_first(b, temps, zeros, spread, tried)))
            }
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Renames a local in a statement, where it is read, set or declared.
fn rename_stmt(s: &mut Stmt, from: &Expr, to: &Expr, old: &str, new: &str) {
    if let Stmt::Let { name, .. } = s {
        if name == old {
            *name = new.to_string();
        }
    }
    super::loops::replace_stmt(s, from, to);
}

/// Drops setting a local to its zero before anything else uses it, in a function, whose locals
/// start at their zeros. `zeros` are the locals, with the ways each one's zero is written. Gives
/// the locals it dropped a start of.
pub fn drop_zero_starts(body: &mut Vec<Stmt>, zeros: &HashMap<String, Vec<Expr>>) -> HashSet<String> {
    let mut dropped = HashSet::new();
    let mut k = 0;
    while k < body.len() {
        let start = match &body[k] {
            Stmt::Assign { target: Expr { kind: ExprKind::Name(n), .. }, value, .. } => {
                zeros.get(n).is_some_and(|z| z.iter().any(|z| super::loops::same(z, value))) && !mentions_any(&body[..k], n)
            }
            _ => false,
        };
        if start {
            if let Stmt::Assign { target: Expr { kind: ExprKind::Name(n), .. }, .. } = body.remove(k) {
                dropped.insert(n);
            }
        } else {
            k += 1;
        }
    }
    dropped
}

/// Drops setting a local to the value its `let` just gave it.
pub fn drop_repeats(body: &mut Vec<Stmt>) {
    let mut k = 0;
    while k < body.len() {
        match &mut body[k] {
            Stmt::If { then, otherwise, .. } => {
                drop_repeats(then);
                drop_repeats(otherwise);
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => drop_repeats(body),
            Stmt::Match { arms, otherwise, .. } => {
                arms.iter_mut().for_each(|(_, b)| drop_repeats(b));
                if let Some(b) = otherwise {
                    drop_repeats(b);
                }
            }
            _ => {}
        }
        let repeat = match (&body[k], body.get(k + 1)) {
            (Stmt::Let { name, value: Some(value), .. }, Some(Stmt::Assign { target: Expr { kind: ExprKind::Name(n), .. }, value: again, .. })) => {
                n == name && constant(value) && super::loops::same(value, again)
            }
            _ => false,
        };
        if repeat {
            body.remove(k + 1);
        } else {
            k += 1;
        }
    }
}

/// Numbers the compiler's locals of the same name in the order the body first uses them, as
/// `value`, `value2`, `value3`: the compiler numbers them by the nodes it made, which says
/// nothing about the source, and differs between two builds of it. Only the names in `eligible`
/// are renumbered, each to the lowest number free: no name the body uses otherwise, and none of
/// `reserved`, the names the Blueprint itself has, in lower case, since the engine's names ignore
/// case.
pub fn renumber(body: &mut [Stmt], eligible: &HashSet<String>, reserved: &HashSet<String>) {
    // Every name the body uses, in lower case, since the engine's names ignore case.
    let mut eligible = eligible.clone();
    let mut named = HashSet::new();
    body.iter().for_each(|s| names_in(s, &mut named));
    distinct_lets(body, &mut eligible, &mut HashSet::new(), &mut named);
    let eligible = &eligible;
    let mut order: Vec<String> = Vec::new();
    first_uses(body, eligible, &mut order);
    let base = |n: &str| -> (String, u32) {
        let digits = n.len() - n.trim_end_matches(|c: char| c.is_ascii_digit()).len();
        match n[n.len() - digits..].parse::<u32>() {
            Ok(k) if digits > 0 && k >= 2 && !n[..n.len() - digits].is_empty() => (n[..n.len() - digits].to_string(), k),
            _ => (n.to_string(), 1),
        }
    };
    let mut groups: HashMap<String, Vec<String>> = HashMap::new();
    for n in &order {
        groups.entry(base(n).0).or_default().push(n.clone());
    }
    let lower: HashSet<String> = used_lower(&groups);
    let mut map = HashMap::new();
    for (stem, used) in &groups {
        let mut k = 1;
        for from in used {
            let to = loop {
                let candidate = if k == 1 { stem.clone() } else { format!("{stem}{k}") };
                k += 1;
                let other = !lower.contains(&candidate.to_lowercase()) && named.contains(&candidate.to_lowercase());
                if !other && !reserved.contains(&candidate.to_lowercase()) {
                    break candidate;
                }
            };
            if *from != to {
                map.insert(from.clone(), to);
            }
        }
    }
    if !map.is_empty() {
        body.iter_mut().for_each(|s| rename_all(s, &map));
    }
    alike_lets(body);
}

/// Adjacent `let`s of the same value, as two Break nodes of one struct give, numbered and placed
/// in the order the code after them reads them. Loom's build evaluates such a value where it is
/// read, not where it is declared, so a rebuild declares them in that order, and they come back
/// so. Swapping two `let`s of one value changes nothing but their names.
fn alike_lets(block: &mut [Stmt]) {
    let mut start = 0;
    while start < block.len() {
        let value_of = |s: &Stmt| if let Stmt::Let { value: Some(value), .. } = s { Some(value.clone()) } else { None };
        let Some(value) = value_of(&block[start]) else {
            start += 1;
            continue;
        };
        let mut end = start + 1;
        while end < block.len() && value_of(&block[end]).is_some_and(|v| super::loops::same(&v, &value)) {
            end += 1;
        }
        if end - start >= 2 {
            let names: Vec<String> = block[start..end].iter().filter_map(|s| if let Stmt::Let { name, .. } = s { Some(name.clone()) } else { None }).collect();
            // The names in the order the rest of the block first reads them.
            let mut read = Vec::new();
            for s in block[end..].iter_mut() {
                let mut seen = Vec::new();
                each_expr(&mut s.clone(), &mut |x: &mut Expr| {
                    if let ExprKind::Name(n) = &x.kind {
                        seen.push(n.clone());
                    }
                });
                for n in seen {
                    if names.contains(&n) && !read.contains(&n) {
                        read.push(n);
                    }
                }
            }
            if read.len() == names.len() {
                // The lowest number goes to the first read.
                let mut numbered = names.clone();
                numbered.sort_by_key(|n| {
                    let digits = n.len() - n.trim_end_matches(|c: char| c.is_ascii_digit()).len();
                    n[n.len() - digits..].parse::<u32>().unwrap_or(1)
                });
                let map: HashMap<String, String> = read.iter().cloned().zip(numbered.iter().cloned()).filter(|(a, b)| a != b).collect();
                if !map.is_empty() {
                    block.iter_mut().for_each(|s| rename_all(s, &map));
                }
                block[start..end].sort_by_key(|s| if let Stmt::Let { name, .. } = s { numbered.iter().position(|n| n == name) } else { None });
            }
        }
        start = end;
    }
}

/// Gives each `let` of a name `eligible` that another `let` in the body already declared a name of
/// its own, which `eligible` then holds too. The compiler reaches code from two places by jumping
/// to it, and the lift writes it out at each, where a source cannot declare the same name twice.
fn distinct_lets(block: &mut [Stmt], eligible: &mut HashSet<String>, seen: &mut HashSet<String>, named: &mut HashSet<String>) {
    for k in 0..block.len() {
        if let Stmt::Let { name, .. } = &block[k] {
            if eligible.contains(name) && !seen.insert(name.clone()) {
                let name = name.clone();
                let stem = name.trim_end_matches(|c: char| c.is_ascii_digit());
                let stem = if stem.is_empty() { name.as_str() } else { stem };
                let fresh = (2..).map(|n| format!("{stem}{n}")).find(|c| !named.contains(&c.to_lowercase())).expect("a free name");
                named.insert(fresh.to_lowercase());
                let map = HashMap::from([(name, fresh.clone())]);
                block[k..].iter_mut().for_each(|s| rename_all(s, &map));
                eligible.insert(fresh.clone());
                seen.insert(fresh);
            }
            continue;
        }
        match &mut block[k] {
            Stmt::If { then, otherwise, .. } => {
                distinct_lets(then, eligible, seen, named);
                distinct_lets(otherwise, eligible, seen, named);
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => distinct_lets(body, eligible, seen, named),
            Stmt::Labelled { looped, .. } => distinct_lets(std::slice::from_mut(looped.as_mut()), eligible, seen, named),
            Stmt::Match { arms, otherwise, .. } => {
                arms.iter_mut().for_each(|(_, b)| distinct_lets(b, eligible, seen, named));
                if let Some(b) = otherwise {
                    distinct_lets(b, eligible, seen, named);
                }
            }
            _ => {}
        }
    }
}

/// The names being renumbered, in lower case.
fn used_lower(groups: &HashMap<String, Vec<String>>) -> HashSet<String> {
    groups.values().flatten().map(|n| n.to_lowercase()).collect()
}

/// Every name a statement reads, sets or binds, in lower case.
fn names_in(s: &Stmt, out: &mut HashSet<String>) {
    fn expr(x: &Expr, out: &mut HashSet<String>) {
        let all = |ys: &[Expr], out: &mut HashSet<String>| ys.iter().for_each(|y| expr(y, out));
        match &x.kind {
            ExprKind::Name(n) => {
                out.insert(n.to_lowercase());
            }
            ExprKind::Unary(_, a) | ExprKind::Member(a, _) => expr(a, out),
            ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
                expr(a, out);
                expr(b, out);
            }
            ExprKind::Call(_, args, _) | ExprKind::ArrayLiteral(args) => all(args, out),
            ExprKind::Make(_, fields) => fields.iter().for_each(|(_, v)| expr(v, out)),
            ExprKind::Named(_, v) => expr(v, out),
            ExprKind::MapLiteral(entries) => entries.iter().for_each(|(k, v)| {
                expr(k, out);
                expr(v, out);
            }),
            ExprKind::Method(o, _, args) => {
                expr(o, out);
                all(args, out);
            }
            ExprKind::If(c, a, b) => {
                expr(c, out);
                expr(a, out);
                expr(b, out);
            }
            ExprKind::Match(v, arms, other) => {
                expr(v, out);
                for (values, a) in arms {
                    all(values, out);
                    expr(a, out);
                }
                expr(other, out);
            }
            _ => {}
        }
    }
    let block = |b: &[Stmt], out: &mut HashSet<String>| b.iter().for_each(|s| names_in(s, out));
    match s {
        Stmt::Let { name, value, .. } => {
            out.insert(name.to_lowercase());
            if let Some(value) = value {
                expr(value, out);
            }
        }
        Stmt::Assign { target, value, .. } | Stmt::Compound { target, value, .. } => {
            expr(target, out);
            expr(value, out);
        }
        Stmt::Return { value, .. } => value.iter().for_each(|v| expr(v, out)),
        Stmt::While { cond, body, .. } => {
            expr(cond, out);
            block(body, out);
        }
        Stmt::For { names, items, body, .. } => {
            out.extend(names.iter().map(|n| n.to_lowercase()));
            expr(items, out);
            block(body, out);
        }
        Stmt::Count { name, first, last, body, .. } => {
            out.insert(name.to_lowercase());
            expr(first, out);
            expr(last, out);
            block(body, out);
        }
        Stmt::If { cond, then, otherwise, .. } => {
            expr(cond, out);
            block(then, out);
            block(otherwise, out);
        }
        Stmt::Match { value, arms, otherwise, .. } => {
            expr(value, out);
            for (values, b) in arms {
                values.iter().for_each(|v| expr(v, out));
                block(b, out);
            }
            otherwise.iter().for_each(|b| block(b, out));
        }
        Stmt::Labelled { looped, .. } => names_in(looped, out),
        Stmt::Expr(x) => expr(x, out),
        Stmt::Comment(_) => {}
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
}

/// Each of `eligible` a body uses, in the order it first uses them.
fn first_uses(body: &[Stmt], eligible: &HashSet<String>, order: &mut Vec<String>) {
    for s in body {
        let mut here: Vec<&String> = eligible.iter().filter(|n| !order.contains(n) && mentions(s, n)).collect();
        here.sort();
        // A block's statements say more exactly which comes first.
        let inner: Vec<&[Stmt]> = match s {
            Stmt::If { then, otherwise, .. } => vec![then, otherwise],
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => vec![body],
            Stmt::Labelled { looped, .. } => vec![std::slice::from_ref(looped.as_ref())],
            Stmt::Match { arms, otherwise, .. } => arms.iter().map(|(_, b)| b.as_slice()).chain(otherwise.as_deref()).collect(),
            _ => vec![],
        };
        let header: Vec<String> = here.iter().filter(|n| !inner.iter().any(|b| mentions_any(b, n))).map(|n| n.to_string()).collect();
        order.extend(header);
        for b in inner {
            first_uses(b, eligible, order);
        }
        order.extend(here.into_iter().filter(|n| !order.contains(n)).cloned().collect::<Vec<_>>());
    }
}

/// Renames every name in `map` at once, wherever a statement reads, sets or binds it.
fn rename_all(s: &mut Stmt, map: &HashMap<String, String>) {
    let name = |n: &mut String| {
        if let Some(to) = map.get(n) {
            *n = to.clone();
        }
    };
    let x = |e: &mut Expr| rename_expr(e, map);
    match s {
        Stmt::Let { name: n, value, .. } => {
            name(n);
            if let Some(value) = value {
                x(value);
            }
        }
        Stmt::Assign { target, value, .. } | Stmt::Compound { target, value, .. } => {
            x(target);
            x(value);
        }
        Stmt::Return { value, .. } => {
            if let Some(v) = value {
                x(v);
            }
        }
        Stmt::While { cond, body, .. } => {
            x(cond);
            body.iter_mut().for_each(|s| rename_all(s, map));
        }
        Stmt::For { names, items, body, .. } => {
            names.iter_mut().for_each(name);
            x(items);
            body.iter_mut().for_each(|s| rename_all(s, map));
        }
        Stmt::Count { name: n, first, last, body, .. } => {
            name(n);
            x(first);
            x(last);
            body.iter_mut().for_each(|s| rename_all(s, map));
        }
        Stmt::If { cond, then, otherwise, .. } => {
            x(cond);
            then.iter_mut().chain(otherwise.iter_mut()).for_each(|s| rename_all(s, map));
        }
        Stmt::Match { value, arms, otherwise, .. } => {
            x(value);
            for (values, b) in arms.iter_mut() {
                values.iter_mut().for_each(|v| rename_expr(v, map));
                b.iter_mut().for_each(|s| rename_all(s, map));
            }
            if let Some(b) = otherwise {
                b.iter_mut().for_each(|s| rename_all(s, map));
            }
        }
        Stmt::Labelled { looped, .. } => rename_all(looped, map),
        Stmt::Expr(e) => x(e),
        Stmt::Comment(_) => {}
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
}

fn rename_expr(x: &mut Expr, map: &HashMap<String, String>) {
    let r = |y: &mut Expr| rename_expr(y, map);
    match &mut x.kind {
        ExprKind::Name(n) => {
            if let Some(to) = map.get(n) {
                *n = to.clone();
            }
        }
        ExprKind::Unary(_, a) | ExprKind::Member(a, _) => r(a),
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
            r(a);
            r(b);
        }
        ExprKind::Call(_, args, _) | ExprKind::ArrayLiteral(args) => args.iter_mut().for_each(r),
        ExprKind::Make(_, fields) => fields.iter_mut().for_each(|(_, v)| r(v)),
        ExprKind::Named(_, v) => r(v),
        ExprKind::MapLiteral(entries) => entries.iter_mut().for_each(|(k, v)| {
            rename_expr(k, map);
            rename_expr(v, map);
        }),
        ExprKind::Method(o, _, args) => {
            r(o);
            args.iter_mut().for_each(|a| rename_expr(a, map));
        }
        ExprKind::If(c, a, b) => {
            r(c);
            rename_expr(a, map);
            rename_expr(b, map);
        }
        ExprKind::Match(v, arms, other) => {
            r(v);
            for (values, a) in arms.iter_mut() {
                values.iter_mut().for_each(|v| rename_expr(v, map));
                rename_expr(a, map);
            }
            rename_expr(other, map);
        }
        _ => {}
    }
}

/// Writes each struct a Make Struct node fills a field at a time back as the struct it makes:
/// `t.A = a`, `t.B = b`, then the one statement that reads `t`, is that statement reading
/// `Struct(A: a, B: b)`. `structs` are the temporaries that hold structs, with the struct's name
/// and the ways each field's zero is written, which a field set to its zero leaves out. A field it
/// does not set is its zero, since nothing else sets the temporary.
pub fn struct_literals(body: &mut Vec<Stmt>, structs: &HashMap<String, StructZeros>) {
    let mut tried = HashSet::new();
    loop {
        let mut next = body.clone();
        let Some(temp) = struct_first(&mut next, structs, &tried) else { return };
        if !mentions_any(&next, &temp) {
            *body = next;
        }
        tried.insert(temp);
    }
}

/// A struct's name, and the ways each of its fields' zero is written.
pub type StructZeros = (String, HashMap<String, Vec<Expr>>);

fn struct_first(block: &mut Vec<Stmt>, structs: &HashMap<String, StructZeros>, tried: &HashSet<String>) -> Option<String> {
    let field_set = |s: &Stmt| match s {
        Stmt::Assign { target: Expr { kind: ExprKind::Member(object, field), .. }, value, .. } => match &object.kind {
            ExprKind::Name(n) => Some((n.clone(), field.clone(), value.clone())),
            _ => None,
        },
        _ => None,
    };
    for k in 0..block.len() {
        if let Some((temp, ..)) = field_set(&block[k]) {
            if let Some((name, zeros)) = structs.get(&temp).filter(|_| !tried.contains(&temp) && (k == 0 || field_set(&block[k - 1]).is_none_or(|(t, ..)| t != temp))) {
                let mut fields: Vec<(String, Expr)> = Vec::new();
                let mut j = k;
                while let Some((t, field, value)) = block.get(j).and_then(field_set) {
                    if t != temp || fields.iter().any(|(f, _)| *f == field) || mentions_expr(&value, &temp) {
                        break;
                    }
                    fields.push((field, value));
                    j += 1;
                }
                let filled = j - k;
                // The next statement to name it reads it, past any that fill other structs, as
                // the compiler fills each Make Struct before the node that reads them all.
                while block.get(j).and_then(field_set).is_some_and(|(t, _, v)| t != temp && !mentions_expr(&v, &temp)) {
                    j += 1;
                }
                if j < block.len() && !assigns_name(&block[j], &temp) {
                    let mut fields = fields;
                    let zero = |f: &str, v: &Expr| zeros.get(f).is_some_and(|z| z.iter().any(|z| super::loops::same(z, v)));
                    fields.retain(|(f, v)| !zero(f, v));
                    let made = e(ExprKind::Make(name.clone(), fields));
                    super::loops::replace_stmt(&mut block[j], &e(ExprKind::Name(temp.clone())), &made);
                    block.drain(k..k + filled);
                    return Some(temp);
                }
            }
        }
        let found = match &mut block[k] {
            Stmt::If { then, otherwise, .. } => struct_first(then, structs, tried).or_else(|| struct_first(otherwise, structs, tried)),
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => struct_first(body, structs, tried),
            Stmt::Labelled { looped, .. } => match looped.as_mut() {
                Stmt::While { body, .. } | Stmt::For { body, .. } => struct_first(body, structs, tried),
                _ => None,
            },
            Stmt::Match { arms, otherwise, .. } => {
                let mut found = None;
                for (_, b) in arms.iter_mut() {
                    found = struct_first(b, structs, tried);
                    if found.is_some() {
                        break;
                    }
                }
                found.or_else(|| otherwise.as_mut().and_then(|b| struct_first(b, structs, tried)))
            }
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// What a Format Text node compiles to, `KismetTextLibrary.Format(pattern, [FormatArgumentData(..),
/// ..])`, is `format(pattern, Name: value, ..)`, with a value for each name in the pattern, in its order.
/// An array of the arguments the compiler holds in a local of its own, read only by the call, is
/// read in place.
/// Each conversion of several steps, written out as the calls of its steps, made the conversion:
/// `string(KismetSystemLibrary.Conv_ClassToSoftClassReference(c))` is `string(c)`. A step is
/// recognized only once its value is folded into the next's call. `names` gives the name each
/// step's class is written by.
pub fn conversions(body: &mut [Stmt], names: &HashMap<&str, String>) {
    let mut chains: Vec<&crate::builtins::Conversion> = crate::builtins::CONVERSIONS.iter().filter(|c| c.steps.len() > 1).collect();
    // Longer ones first, since a shorter one can end the same way.
    chains.sort_by_key(|c| std::cmp::Reverse(c.steps.len()));
    body.iter_mut().for_each(|s| {
        each_expr(s, &mut |x: &mut Expr| {
            for c in &chains {
                let mut at: &Expr = x;
                let mut whole = true;
                for step in c.steps.iter().rev() {
                    match step_arg(at, step, names) {
                        Some(inner) => at = inner,
                        None => {
                            whole = false;
                            break;
                        }
                    }
                }
                if whole {
                    let value = at.clone();
                    x.kind = ExprKind::Call(c.to.into(), vec![value], false);
                    return;
                }
            }
        })
    });
}

/// `text(string(text(x)))` as `text(x)`: a text made a string and made text again is the text, as
/// the bytecode's reading does where the conversions are not yet folded into one expression.
pub fn texts_made_again(body: &mut [Stmt]) {
    body.iter_mut().for_each(|s| {
        each_expr(s, &mut |x: &mut Expr| {
            let ExprKind::Call(to, args, false) = &x.kind else { return };
            let [Expr { kind: ExprKind::Call(string, inner, false), .. }] = args.as_slice() else { return };
            let [made @ Expr { kind: ExprKind::Call(text, _, false), .. }] = inner.as_slice() else { return };
            if to == "text" && string == "string" && text == "text" {
                *x = made.clone();
            }
        });
    });
}

/// An interface's value made an object, `KismetSystemLibrary.Conv_InterfaceToObject(x)`, where
/// loom makes it one itself: compared, as `x != none`, or cast, as `cast(x, Class)`. Loom's build
/// converts an interface so in both, which the compiler does not, so it is read back as `x`.
/// `library` is the name the library is written by.
pub fn interface_objects(body: &mut [Stmt], library: &str) {
    let unwrap = |x: &mut Expr| {
        if let ExprKind::Method(target, f, args) = &x.kind
            && f == "Conv_InterfaceToObject"
            && matches!(&target.kind, ExprKind::Name(n) if n == library)
            && let [value] = args.as_slice()
        {
            *x = value.clone();
        }
    };
    body.iter_mut().for_each(|s| {
        each_expr(s, &mut |x: &mut Expr| match &mut x.kind {
            ExprKind::Binary(BinaryOp::Eq | BinaryOp::Ne, a, b) => {
                unwrap(a);
                unwrap(b);
            }
            ExprKind::Call(f, args, false) if f == "cast" => {
                if let Some(value) = args.first_mut() {
                    unwrap(value);
                }
            }
            _ => {}
        })
    });
}

/// The value a conversion's step was given, if `x` is that step: a call of its function on its
/// class, or the one-step conversion it already is.
fn step_arg<'e>(x: &'e Expr, step: &crate::builtins::Step, names: &HashMap<&str, String>) -> Option<&'e Expr> {
    match &x.kind {
        ExprKind::Method(target, f, args) if f == step.function && matches!(&target.kind, ExprKind::Name(n) if Some(n) == names.get(step.class)) => {
            match (step.of_enum, args.as_slice()) {
                (None, [value]) | (Some(_), [_, value]) => Some(value),
                _ => None,
            }
        }
        ExprKind::Call(to, args, false) => {
            let one_step = crate::builtins::CONVERSIONS.iter().any(|o| o.to == to && matches!(o.steps, [s] if s.class == step.class && s.function == step.function));
            match args.as_slice() {
                [value] if one_step => Some(value),
                _ => None,
            }
        }
        _ => None,
    }
}

/// An enum called with an int made a byte, `E_Tool(KismetMathLibrary.Conv_IntToByte(n))`, called
/// with the int, as the source wrote it: the call makes it a byte itself. `enums` are the enums
/// called so, and `math` the name KismetMathLibrary is written by.
pub fn enum_calls(body: &mut [Stmt], enums: &HashSet<String>, math: &str) {
    body.iter_mut().for_each(|s| {
        each_expr(s, &mut |x: &mut Expr| {
            let ExprKind::Call(name, args, false) = &mut x.kind else { return };
            if !enums.contains(name.as_str()) {
                return;
            }
            if let [arg] = args.as_mut_slice() {
                if let ExprKind::Method(target, f, inner) = &arg.kind {
                    if f == "Conv_IntToByte" && matches!(&target.kind, ExprKind::Name(n) if n == math) {
                        if let [int] = inner.as_slice() {
                            *arg = int.clone();
                        }
                    }
                }
            }
        })
    });
}

pub fn format_texts(body: &mut Vec<Stmt>, temps: &HashSet<String>) {
    let mut tried = HashSet::new();
    loop {
        let mut next = body.clone();
        let Some(array) = format_array_first(&mut next, temps, &tried) else { break };
        if !mentions_any(&next, &array) {
            *body = next;
        }
        tried.insert(array);
    }
    body.iter_mut().for_each(|s| each_expr(s, &mut format_call));
}

fn format_array_first(block: &mut Vec<Stmt>, temps: &HashSet<String>, tried: &HashSet<String>) -> Option<String> {
    for k in 0..block.len() {
        let set = match &block[k] {
            Stmt::Assign { target: Expr { kind: ExprKind::Name(n), .. }, value, .. } | Stmt::Let { name: n, value: Some(value), .. } => Some((n.clone(), value.clone())),
            _ => None,
        };
        if let (Some((array, items)), Some(next)) = (set, block.get(k + 1)) {
            let read = |x: &Expr| format_args(x).is_some_and(|(p, a)| matches!(&a.kind, ExprKind::Name(n) if *n == array) && format_values(p, &items).is_some());
            if temps.contains(&array) && !tried.contains(&array) && arguments(&items).is_some() && stmt_has(next, &read) {
                let mut found = false;
                each_expr(&mut block[k + 1], &mut |x: &mut Expr| {
                    if !found && read(x) {
                        if let ExprKind::Method(_, _, args) = &mut x.kind {
                            args[1] = items.clone();
                            found = true;
                        }
                    }
                });
                block.remove(k);
                return Some(array);
            }
        }
        let found = match &mut block[k] {
            Stmt::If { then, otherwise, .. } => format_array_first(then, temps, tried).or_else(|| format_array_first(otherwise, temps, tried)),
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => format_array_first(body, temps, tried),
            Stmt::Labelled { looped, .. } => match looped.as_mut() {
                Stmt::While { body, .. } | Stmt::For { body, .. } => format_array_first(body, temps, tried),
                _ => None,
            },
            Stmt::Match { arms, otherwise, .. } => {
                let mut found = None;
                for (_, b) in arms.iter_mut() {
                    found = format_array_first(b, temps, tried);
                    if found.is_some() {
                        break;
                    }
                }
                found.or_else(|| otherwise.as_mut().and_then(|b| format_array_first(b, temps, tried)))
            }
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// A call of `KismetTextLibrary.Format`'s pattern and arguments.
fn format_args(x: &Expr) -> Option<(&Expr, &Expr)> {
    match &x.kind {
        ExprKind::Method(owner, method, args) if method == "Format" && matches!(&owner.kind, ExprKind::Name(n) if n == "KismetTextLibrary") => match args.as_slice() {
            [pattern, array] => Some((pattern, array)),
            _ => None,
        },
        _ => None,
    }
}

/// The arguments an array of FormatArgumentData written out holds, each by its name.
fn arguments(array: &Expr) -> Option<Vec<(String, Expr)>> {
    let ExprKind::ArrayLiteral(items) = &array.kind else { return None };
    let mut out = Vec::new();
    for item in items {
        let ExprKind::Make(name, fields) = &item.kind else { return None };
        if name != "FormatArgumentData" {
            return None;
        }
        let field = |f: &str| fields.iter().find(|(n, _)| n == f).map(|(_, v)| v.clone());
        let Some(Expr { kind: ExprKind::Str(arg), .. }) = field("ArgumentName") else { return None };
        // The type is Int where it is left out, as its zero.
        let ty = match field("ArgumentValueType").map(|t| t.kind) {
            None => "Int".to_string(),
            Some(ExprKind::Member(_, v)) => v,
            Some(_) => return None,
        };
        let unwrap = |v: Option<Expr>, conversion: &str, zero: ExprKind| match v {
            Some(Expr { kind: ExprKind::Method(owner, m, args), .. })
                if m == conversion && args.len() == 1 && matches!(&owner.kind, ExprKind::Name(n) if n == "KismetMathLibrary") =>
            {
                args[0].clone()
            }
            Some(v) => v,
            None => e(zero),
        };
        let value = match ty.as_str() {
            "Int" => match field("ArgumentValueInt") {
                // A byte's value goes through Conv_ByteToInt64, an int's through Conv_IntToInt64.
                Some(Expr { kind: ExprKind::Method(_, m, _), .. }) if m == "Conv_ByteToInt64" => unwrap(field("ArgumentValueInt"), "Conv_ByteToInt64", ExprKind::Int(0)),
                v => unwrap(v, "Conv_IntToInt64", ExprKind::Int(0)),
            },
            "Int64" => field("ArgumentValueInt").unwrap_or(e(ExprKind::Int(0))),
            "Float" => field("ArgumentValueFloat").unwrap_or(e(ExprKind::Float(0.0))),
            "Double" => field("ArgumentValueDouble").unwrap_or(e(ExprKind::Float(0.0))),
            "Text" => field("ArgumentValue").unwrap_or(e(ExprKind::Str(String::new()))),
            "Gender" => field("ArgumentValueGender")?,
            _ => return None,
        };
        out.push((arg, value));
    }
    Some(out)
}

/// `format`'s arguments for a pattern and an array of FormatArgumentData, when the array has an
/// argument for each name in the pattern and no other.
fn format_values(pattern: &Expr, array: &Expr) -> Option<Vec<Expr>> {
    // A pattern written out, or a localized one, whose source string names the values.
    let text = match &pattern.kind {
        ExprKind::Str(text) => text,
        ExprKind::Call(name, args, false) if name == "nsloctext" => match args.as_slice() {
            [_, _, Expr { kind: ExprKind::Str(source), .. }] => source,
            _ => return None,
        },
        _ => return None,
    };
    let mut args = arguments(array)?;
    let names = crate::builtins::format_parameters(text);
    if names.len() != args.len() || !names.iter().all(|n| args.iter().any(|(a, _)| a == n)) {
        return None;
    }
    args.sort_by_key(|(a, _)| names.iter().position(|n| n == a));
    Some(std::iter::once(pattern.clone()).chain(args.into_iter().map(|(name, v)| e(ExprKind::Named(name, Box::new(v))))).collect())
}

fn format_call(x: &mut Expr) {
    if let Some(call) = format_args(x).and_then(|(pattern, array)| format_values(pattern, array)) {
        x.kind = ExprKind::Call("format".into(), call, false);
    }
}

/// Whether any expression of a statement, outside its blocks, is one `f` holds for.
fn stmt_has(s: &Stmt, f: &dyn Fn(&Expr) -> bool) -> bool {
    let mut s = s.clone();
    let mut found = false;
    each_expr(&mut s, &mut |x: &mut Expr| found |= f(x));
    found
}

/// Calls `f` on every expression of a statement and of its blocks, inner ones first.
pub(super) fn each_expr(s: &mut Stmt, f: &mut dyn FnMut(&mut Expr)) {
    fn expr(x: &mut Expr, f: &mut dyn FnMut(&mut Expr)) {
        match &mut x.kind {
            ExprKind::Unary(_, a) | ExprKind::Member(a, _) => expr(a, f),
            ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => {
                expr(a, f);
                expr(b, f);
            }
            ExprKind::Call(_, args, _) | ExprKind::ArrayLiteral(args) => args.iter_mut().for_each(|a| expr(a, f)),
            ExprKind::Make(_, fields) => fields.iter_mut().for_each(|(_, v)| expr(v, f)),
            ExprKind::Named(_, v) => expr(v, f),
            ExprKind::MapLiteral(entries) => entries.iter_mut().for_each(|(k, v)| {
                expr(k, f);
                expr(v, f);
            }),
            ExprKind::Method(o, _, args) => {
                expr(o, f);
                args.iter_mut().for_each(|a| expr(a, f));
            }
            ExprKind::If(c, a, b) => {
                expr(c, f);
                expr(a, f);
                expr(b, f);
            }
            ExprKind::Match(v, arms, other) => {
                expr(v, f);
                for (values, a) in arms {
                    values.iter_mut().for_each(|x| expr(x, f));
                    expr(a, f);
                }
                expr(other, f);
            }
            _ => {}
        }
        f(x);
    }
    let block = |b: &mut [Stmt], f: &mut dyn FnMut(&mut Expr)| b.iter_mut().for_each(|s| each_expr(s, f));
    match s {
        Stmt::Let { value, .. } => {
            if let Some(value) = value {
                expr(value, f);
            }
        }
        Stmt::Assign { target, value, .. } | Stmt::Compound { target, value, .. } => {
            expr(target, f);
            expr(value, f);
        }
        Stmt::Return { value, .. } => value.iter_mut().for_each(|v| expr(v, f)),
        Stmt::While { cond, body, .. } => {
            expr(cond, f);
            block(body, f);
        }
        Stmt::For { items, body, .. } => {
            expr(items, f);
            block(body, f);
        }
        Stmt::Count { first, last, body, .. } => {
            expr(first, f);
            expr(last, f);
            block(body, f);
        }
        Stmt::If { cond, then, otherwise, .. } => {
            expr(cond, f);
            block(then, f);
            block(otherwise, f);
        }
        Stmt::Match { value, arms, otherwise, .. } => {
            expr(value, f);
            for (values, b) in arms {
                values.iter_mut().for_each(|v| expr(v, f));
                block(b, f);
            }
            if let Some(b) = otherwise {
                block(b, f);
            }
        }
        Stmt::Labelled { looped, .. } => each_expr(looped, f),
        Stmt::Expr(x) => expr(x, f),
        Stmt::Comment(_) => {}
        Stmt::Break { .. } | Stmt::Continue { .. } => {}
    }
}

/// Whether a statement sets a name, or a part of it.
fn assigns_name(s: &Stmt, name: &str) -> bool {
    match s {
        Stmt::Assign { target, .. } | Stmt::Compound { target, .. } => root_name(target) == Some(name),
        Stmt::Let { name: n, .. } => n == name,
        _ => false,
    }
}

fn root_name(x: &Expr) -> Option<&str> {
    match &x.kind {
        ExprKind::Name(n) => Some(n),
        ExprKind::Member(o, _) | ExprKind::Index(o, _) => root_name(o),
        _ => None,
    }
}

/// Whether an expression is written out entirely, with nothing to compute or read.
fn constant(x: &Expr) -> bool {
    match &x.kind {
        ExprKind::Int(_) | ExprKind::Float(_) | ExprKind::Bool(_) | ExprKind::Str(_) | ExprKind::Null | ExprKind::Path(_) | ExprKind::EmptyArray => true,
        ExprKind::ArrayLiteral(items) => items.iter().all(constant),
        ExprKind::MapLiteral(entries) => entries.iter().all(|(k, v)| constant(k) && constant(v)),
        ExprKind::Make(_, fields) => fields.iter().all(|(_, v)| constant(v)),
        _ => false,
    }
}

/// Reads each of `temps` set once to a value written out entirely, and read once after, in the
/// same block, as the value itself: loom's build holds an array, a map or a struct written out in
/// a local of its own, and the compiler a literal it passes by reference, and a value written out
/// is the same wherever it is read.
///
/// One of `by_ref` stays a variable where it is passed as an argument, which may take it by
/// reference.
pub fn inline_constants(body: &mut Vec<Stmt>, temps: &HashSet<String>, by_ref: &HashSet<String>) {
    let mut tried = HashSet::new();
    loop {
        let mut next = body.clone();
        let Some(temp) = constant_first(&mut next, temps, by_ref, &tried) else { return };
        if !mentions_any(&next, &temp) {
            *body = next;
        }
        tried.insert(temp);
    }
}

fn constant_first(block: &mut Vec<Stmt>, temps: &HashSet<String>, by_ref: &HashSet<String>, tried: &HashSet<String>) -> Option<String> {
    for k in 0..block.len() {
        if let Stmt::Assign { target: Expr { kind: ExprKind::Name(temp), .. }, value, .. } = &block[k] {
            if temps.contains(temp) && !tried.contains(temp) && constant(value) {
                let (temp, value) = (temp.clone(), value.clone());
                let uses: Vec<usize> = (k + 1..block.len()).filter(|&i| mentions(&block[i], &temp)).collect();
                if let [at] = uses.as_slice() {
                    let held = by_ref.contains(&temp) && argument_in(&block[*at], &temp);
                    if !held && !super::loops::sets(std::slice::from_ref(&block[*at]), &temp) && !assigns_name(&block[*at], &temp) {
                        super::loops::replace_stmt(&mut block[*at], &e(ExprKind::Name(temp.clone())), &value);
                        block.remove(k);
                        return Some(temp);
                    }
                }
            }
        }
        let found = match &mut block[k] {
            Stmt::If { then, otherwise, .. } => constant_first(then, temps, by_ref, tried).or_else(|| constant_first(otherwise, temps, by_ref, tried)),
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => constant_first(body, temps, by_ref, tried),
            Stmt::Labelled { looped, .. } => match looped.as_mut() {
                Stmt::While { body, .. } | Stmt::For { body, .. } => constant_first(body, temps, by_ref, tried),
                _ => None,
            },
            Stmt::Match { arms, otherwise, .. } => {
                let mut found = None;
                for (_, b) in arms.iter_mut() {
                    found = constant_first(b, temps, by_ref, tried);
                    if found.is_some() {
                        break;
                    }
                }
                found.or_else(|| otherwise.as_mut().and_then(|b| constant_first(b, temps, by_ref, tried)))
            }
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// Whether a statement passes a name itself as a call's argument.
fn argument_in(s: &Stmt, name: &str) -> bool {
    fn in_expr(x: &Expr, name: &str) -> bool {
        let is = |a: &Expr| matches!(&a.kind, ExprKind::Name(n) if n == name);
        match &x.kind {
            ExprKind::Call(_, args, _) => args.iter().any(|a| is(a) || in_expr(a, name)),
            ExprKind::Method(o, _, args) => in_expr(o, name) || args.iter().any(|a| is(a) || in_expr(a, name)),
            ExprKind::Unary(_, a) | ExprKind::Member(a, _) => in_expr(a, name),
            ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => in_expr(a, name) || in_expr(b, name),
            ExprKind::ArrayLiteral(items) => items.iter().any(|a| in_expr(a, name)),
            ExprKind::Make(_, fields) => fields.iter().any(|(_, v)| in_expr(v, name)),
            // A value given by name is passed as itself.
            ExprKind::Named(_, v) => is(v) || in_expr(v, name),
            ExprKind::MapLiteral(entries) => entries.iter().any(|(k, v)| in_expr(k, name) || in_expr(v, name)),
            ExprKind::If(c, a, b) => in_expr(c, name) || in_expr(a, name) || in_expr(b, name),
            ExprKind::Match(v, arms, other) => in_expr(v, name) || arms.iter().any(|(vs, a)| vs.iter().any(|v| in_expr(v, name)) || in_expr(a, name)) || in_expr(other, name),
            _ => false,
        }
    }
    match s {
        Stmt::Let { value: Some(value), .. } | Stmt::Expr(value) => in_expr(value, name),
        Stmt::Assign { target, value, .. } | Stmt::Compound { target, value, .. } => in_expr(target, name) || in_expr(value, name),
        Stmt::Return { value: Some(v), .. } => in_expr(v, name),
        Stmt::If { cond, .. } | Stmt::While { cond, .. } => in_expr(cond, name),
        Stmt::For { items, .. } => in_expr(items, name),
        Stmt::Match { value, .. } => in_expr(value, name),
        _ => false,
    }
}

/// Writes each array that loom's build fills an item at a time back as the literal it was:
/// `a.Clear()`, then `a.Add(item)` for each item, is `a = [items]`. An item may be held in one of
/// `temps` set right before its add, when nothing else uses it. `a.Clear()` alone is `a = []`.
/// `arrays` are the locals that hold arrays, since a set or a map is cleared the same way.
pub fn array_literals(body: &mut Vec<Stmt>, temps: &HashSet<String>, arrays: &HashSet<String>) {
    let mut tried = 0;
    loop {
        let mut next = body.clone();
        let mut seen = 0;
        let Some(held) = literal_first(&mut next, temps, arrays, tried, &mut seen) else { return };
        if held.iter().all(|t| !mentions_any(&next, t)) {
            *body = next;
        } else {
            tried += 1;
        }
    }
}

/// Converts the first fill, in the body or any block inside it, after the first `skip`, and
/// gives the temporaries that held its items.
fn literal_first(block: &mut Vec<Stmt>, temps: &HashSet<String>, arrays: &HashSet<String>, skip: usize, seen: &mut usize) -> Option<Vec<String>> {
    for k in 0..block.len() {
        if let Some((target, end, items, held)) = fill_at(block, k, temps, arrays) {
            if *seen == skip {
                let span = Span::default();
                let value = if items.is_empty() { e(ExprKind::EmptyArray) } else { e(ExprKind::ArrayLiteral(items)) };
                block.splice(k..end, [Stmt::Assign { target, value, span }]);
                return Some(held);
            }
            *seen += 1;
        }
        let found = match &mut block[k] {
            Stmt::If { then, otherwise, .. } => literal_first(then, temps, arrays, skip, seen).or_else(|| literal_first(otherwise, temps, arrays, skip, seen)),
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => literal_first(body, temps, arrays, skip, seen),
            Stmt::Labelled { looped, .. } => match looped.as_mut() {
                Stmt::While { body, .. } | Stmt::For { body, .. } => literal_first(body, temps, arrays, skip, seen),
                _ => None,
            },
            Stmt::Match { arms, otherwise, .. } => {
                let mut found = None;
                for (_, b) in arms.iter_mut() {
                    found = literal_first(b, temps, arrays, skip, seen);
                    if found.is_some() {
                        break;
                    }
                }
                found.or_else(|| otherwise.as_mut().and_then(|b| literal_first(b, temps, arrays, skip, seen)))
            }
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

/// A fill starting at `block[k]`: the array, where it ends, its items, and the temporaries that
/// held them.
fn fill_at(block: &[Stmt], k: usize, temps: &HashSet<String>, arrays: &HashSet<String>) -> Option<(Expr, usize, Vec<Expr>, Vec<String>)> {
    let method = |s: &Stmt, name: &str| match s {
        Stmt::Expr(Expr { kind: ExprKind::Method(target, m, args), .. }) if m == name => Some(((**target).clone(), args.clone())),
        _ => None,
    };
    let (target, args) = method(&block[k], "Clear")?;
    let ExprKind::Name(array) = &target.kind else { return None };
    if !args.is_empty() || !arrays.contains(array) {
        return None;
    }
    let same = |x: &Expr| matches!(&x.kind, ExprKind::Name(n) if n == array);
    let (mut items, mut held) = (Vec::new(), Vec::new());
    let mut j = k + 1;
    loop {
        // An item held in a temporary set right before its add.
        if let (Some(Stmt::Assign { target: Expr { kind: ExprKind::Name(t), .. }, value, .. }), Some(add)) = (block.get(j), block.get(j + 1)) {
            if let Some((added, args)) = method(add, "Add") {
                if temps.contains(t) && same(&added) && matches!(args.as_slice(), [Expr { kind: ExprKind::Name(n), .. }] if n == t) && !mentions_expr(value, t) {
                    items.push(value.clone());
                    held.push(t.clone());
                    j += 2;
                    continue;
                }
            }
        }
        match block.get(j).and_then(|s| method(s, "Add")) {
            Some((added, args)) if same(&added) && args.len() == 1 && !mentions_expr(&args[0], array) => {
                items.push(args[0].clone());
                j += 1;
            }
            _ => break,
        }
    }
    // A clear that more adds follow later, once what comes between is read as values, waits.
    if items.is_empty() && block[j..].iter().any(|s| method(s, "Add").is_some_and(|(added, _)| same(&added))) {
        return None;
    }
    Some((target, j, items, held))
}

/// Whether any statement of a body uses a name.
pub fn mentions_any(body: &[Stmt], name: &str) -> bool {
    body.iter().any(|s| mentions(s, name))
}

pub fn mentions(s: &Stmt, name: &str) -> bool {
    match s {
        Stmt::Let { name: n, value, .. } => n == name || value.as_ref().is_some_and(|v| mentions_expr(v, name)),
        Stmt::Assign { target, value, .. } | Stmt::Compound { target, value, .. } => mentions_expr(target, name) || mentions_expr(value, name),
        Stmt::Return { value, .. } => value.as_ref().is_some_and(|v| mentions_expr(v, name)),
        Stmt::While { cond, body, .. } => mentions_expr(cond, name) || mentions_any(body, name),
        Stmt::For { names, items, body, .. } => names.iter().any(|n| n == name) || mentions_expr(items, name) || mentions_any(body, name),
        Stmt::Count { name: n, first, last, body, .. } => n == name || mentions_expr(first, name) || mentions_expr(last, name) || mentions_any(body, name),
        Stmt::If { cond, then, otherwise, .. } => mentions_expr(cond, name) || mentions_any(then, name) || mentions_any(otherwise, name),
        Stmt::Match { value, arms, otherwise, .. } => {
            mentions_expr(value, name)
                || arms.iter().any(|(vs, b)| vs.iter().any(|v| mentions_expr(v, name)) || mentions_any(b, name))
                || otherwise.as_ref().is_some_and(|b| mentions_any(b, name))
        }
        Stmt::Break { .. } | Stmt::Continue { .. } => false,
        Stmt::Labelled { looped, .. } => mentions(looped, name),
        Stmt::Expr(x) => mentions_expr(x, name),
        Stmt::Comment(_) => false,
    }
}

pub fn mentions_expr(x: &Expr, name: &str) -> bool {
    let m = |y: &Expr| mentions_expr(y, name);
    match &x.kind {
        ExprKind::Name(n) => n == name,
        ExprKind::Unary(_, a) => m(a),
        ExprKind::Binary(_, a, b) | ExprKind::Index(a, b) => m(a) || m(b),
        ExprKind::Call(_, args, _) | ExprKind::ArrayLiteral(args) => args.iter().any(m),
        ExprKind::Make(_, fields) => fields.iter().any(|(_, v)| m(v)),
        ExprKind::Named(_, v) => m(v),
        ExprKind::MapLiteral(entries) => entries.iter().any(|(k, v)| m(k) || m(v)),
        ExprKind::Member(o, _) => m(o),
        ExprKind::Method(o, _, args) => m(o) || args.iter().any(m),
        ExprKind::If(c, a, b) => m(c) || m(a) || m(b),
        ExprKind::Match(v, arms, other) => m(v) || arms.iter().any(|(vs, a)| vs.iter().any(m) || m(a)) || m(other),
        _ => false,
    }
}

/// Whether a local's first use in the body reads it, so its value comes from before the body
/// runs: for the event graph, from another event.
///
/// `fields` are the local's fields, when it is a struct: setting each of them in turn, as Make
/// Struct does, sets the whole of it.
pub fn read_first(body: &[Stmt], name: &str, fields: &[String]) -> bool {
    walk(body, name, fields).unwrap_or(false)
}

/// Whether the statements from the first set every one of `fields` of `name` in turn.
fn sets_every_field(body: &[Stmt], name: &str, fields: &[String]) -> bool {
    let mut set: HashSet<&str> = HashSet::new();
    for s in body {
        let Stmt::Assign { target: Expr { kind: ExprKind::Member(object, field), .. }, value, .. } = s else { break };
        if !matches!(&object.kind, ExprKind::Name(n) if n == name) || mentions_expr(value, name) {
            break;
        }
        set.insert(field);
    }
    !fields.is_empty() && fields.iter().all(|f| set.contains(f.as_str()))
}

/// Some(true) when the first use reads the local, Some(false) when it sets it, None when the
/// body does not use it.
fn walk(body: &[Stmt], name: &str, fields: &[String]) -> Option<bool> {
    for (i, s) in body.iter().enumerate() {
        let found = match s {
            Stmt::Assign { target, value, .. } => {
                if mentions_expr(value, name) {
                    Some(true)
                } else if matches!(&target.kind, ExprKind::Name(n) if n == name) || sets_every_field(&body[i..], name, fields) {
                    Some(false)
                } else if mentions_expr(target, name) {
                    Some(true)
                } else {
                    None
                }
            }
            Stmt::Let { name: n, value, .. } => {
                if value.as_ref().is_some_and(|v| mentions_expr(v, name)) {
                    Some(true)
                } else if n == name {
                    Some(false)
                } else {
                    None
                }
            }
            Stmt::If { cond, then, otherwise, .. } => {
                if mentions_expr(cond, name) {
                    Some(true)
                } else {
                    match (walk(then, name, fields), walk(otherwise, name, fields)) {
                        (Some(true), _) | (_, Some(true)) => Some(true),
                        (Some(false), Some(false)) => Some(false),
                        // Set on one side only: the other side goes on with the value from
                        // before, so it is read first when anything after the if reads it.
                        (Some(false), None) | (None, Some(false)) => Some(mentions_any(&body[i + 1..], name)),
                        (None, None) => None,
                    }
                }
            }
            Stmt::While { cond, body, .. } => {
                if mentions_expr(cond, name) {
                    Some(true)
                } else {
                    walk(body, name, fields)
                }
            }
            Stmt::Labelled { looped, .. } => walk(std::slice::from_ref(looped), name, fields),
            // A name a `for` binds is its own there, not the local.
            Stmt::For { names, items, body, .. } => {
                if mentions_expr(items, name) {
                    Some(true)
                } else if names.iter().any(|n| n == name) {
                    None
                } else {
                    walk(body, name, fields)
                }
            }
            Stmt::Count { name: n, first, last, body, .. } => {
                if mentions_expr(first, name) || mentions_expr(last, name) {
                    Some(true)
                } else if n == name {
                    None
                } else {
                    walk(body, name, fields)
                }
            }
            other if mentions(other, name) => Some(true),
            _ => None,
        };
        if found.is_some() {
            return found;
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::syntax::{parse_source, Item, Source};

    #[test]
    fn a_text_made_a_string_and_text_again_is_the_text() {
        let body = "    Show(text(string(text(Group))), text(string(Title)))\n";
        assert_eq!(passed(body, |b| texts_made_again(b)), "    Show(text(Group), text(string(Title)))\n");
    }

    /// A function's body, given as source, passed through `pass`, as printed.
    #[test]
    fn a_format_text_node_is_format() {
        let body = "    args = [FormatArgumentData(ArgumentName: \"B\", ArgumentValueType: EFormatArgumentType.Text, ArgumentValue: Title), \
                    FormatArgumentData(ArgumentName: \"A\", ArgumentValueInt: KismetMathLibrary.Conv_IntToInt64(Total))]\n    \
                    Show(KismetTextLibrary.Format(\"{A} {B}\", args))\n";
        assert_eq!(passed(body, |b| format_texts(b, &names(&["args"]))), "    Show(format(\"{A} {B}\", A: Total, B: Title))\n");
        // An array the source reads again stays, and so does a pattern that names another argument.
        let kept = format!("{body}    Show2(args)\n");
        assert_eq!(passed(&kept, |b| format_texts(b, &names(&["args"]))), kept);
        let other = body.replace("{A} {B}", "{A} {C}");
        assert_eq!(passed(&other, |b| format_texts(b, &names(&["args"]))), other);
    }

    #[test]
    fn a_value_loom_chose_folds_only_where_its_read_runs_first() {
        let fold = |b: &mut Vec<Stmt>| super::super::loom_built::chosen_values(b, &names(&["v", "found"]), &names(&["found"]));
        let choice = "    if Total > 1 {\n        v = 1\n    } else {\n        v = 2\n    }\n";
        assert_eq!(passed(&format!("{choice}    Show(v)\n"), fold), "    Show(if Total > 1 { 1 } else { 2 })\n");
        // Whether get_row found its row is the call, and its opposite the call negated.
        let row = "    if Look() {\n        found = false\n    } else {\n        found = true\n    }\n    Show(found)\n";
        assert_eq!(passed(row, fold), "    Show(!Look())\n");
        // A call that runs before the read, a second read, or a read after the next statement keeps
        // the choice where it was.
        for kept in [format!("{choice}    Show(Other(), v)\n"), format!("{choice}    Show(v, v)\n"), format!("{choice}    Show(1)\n    Show(v)\n")] {
            assert_eq!(passed(&kept, fold), kept);
        }
    }

    #[test]
    fn a_local_an_if_reads_before_its_branch_sets_it_is_declared_at_the_top() {
        let ty = crate::syntax::TypeName { name: "bool".into(), span: Span::default() };
        let locals = vec![("hit".to_string(), ty, Expr { kind: ExprKind::Bool(false), span: Span::default() })];
        let body = "    if !hit {\n        hit = true\n    }\n";
        assert_eq!(passed(body, |b| declare(b, &locals, &HashSet::new(), &HashSet::new())), format!("    let hit: bool = false\n{body}"));
    }

    fn passed(body: &str, pass: impl Fn(&mut Vec<Stmt>)) -> String {
        let text = format!("blueprint B : Actor at /Game/B\nvar Total: int\nfn F() {{\n{body}}}\n");
        let Source::Blueprint(mut file) = parse_source(&text).unwrap() else { unreachable!() };
        let Some(Item::Fn { body, .. }) = file.items.iter_mut().find(|i| matches!(i, Item::Fn { .. })) else { unreachable!() };
        pass(body);
        let printed = super::super::print::source(&Source::Blueprint(file));
        printed.split_once("{\n").unwrap().1.strip_suffix("}\n").unwrap().to_string()
    }

    fn names(names: &[&str]) -> HashSet<String> {
        names.iter().map(|n| n.to_string()).collect()
    }

    fn merged(body: &str, spread: &[&str]) -> String {
        passed(body, |b| merge_copies(b, &names(&["t"]), &HashMap::new(), &names(spread)))
    }

    #[test]
    fn a_temporary_copied_into_a_local_is_that_local() {
        let body = "    t = Total + 1\n    local = t\n";
        assert_eq!(merged(body, &[]), "    local = Total + 1\n");
        // Set across statements, only where nothing else can read the local in between.
        let apart = "    t = Total + 1\n    Total = 2\n    local = t\n";
        assert_eq!(merged(apart, &["local"]), "    local = Total + 1\n    Total = 2\n");
        assert_eq!(merged(apart, &[]), apart);
    }

    #[test]
    fn the_compilers_locals_are_numbered_in_the_order_they_are_used() {
        let body = "    let value2 = 1\n    let value = value2 + 1\n    Total = value + value3\n";
        let renumbered = passed(body, |b| renumber(b, &names(&["value", "value2", "value3"]), &HashSet::new()));
        assert_eq!(renumbered, "    let value = 1\n    let value2 = value + 1\n    Total = value2 + value3\n");
        // A name that is not the compiler's keeps its number, and the lowest free is taken.
        let kept = passed(body, |b| renumber(b, &names(&["value", "value3"]), &HashSet::new()));
        assert_eq!(kept, "    let value2 = 1\n    let value = value2 + 1\n    Total = value + value3\n");
        let gaps = "    let value4 = 1\n    Total = value4 + value6\n";
        assert_eq!(passed(gaps, |b| renumber(b, &names(&["value4", "value6"]), &names(&["value"]))), "    let value2 = 1\n    Total = value2 + value3\n");
        // Code the lift wrote out twice declares its locals twice; the second gets names of its own.
        let twice = "    if A {\n        let value2 = F()\n        Total = value2.X\n    }\n    let value2 = F()\n    Total = value2.X\n";
        assert_eq!(
            passed(twice, |b| renumber(b, &names(&["value2"]), &HashSet::new())),
            "    if A {\n        let value = F()\n        Total = value.X\n    }\n    let value2 = F()\n    Total = value2.X\n"
        );
    }

    #[test]
    fn setting_a_local_to_what_its_let_gave_it_is_dropped() {
        assert_eq!(passed("    let a: array<int> = []\n    a = []\n    a = [1]\n", drop_repeats), "    let a: array<int> = []\n    a = [1]\n");
    }

    #[test]
    fn a_temporary_set_a_field_at_a_time_is_not_merged() {
        // The local would keep its other fields, which the temporary starts with at zero.
        let body = "    t.X = 1\n    local = t\n";
        assert_eq!(merged(body, &["local"]), body);
    }

    #[test]
    fn an_array_filled_an_item_at_a_time_is_its_literal() {
        let arrays = names(&["a"]);
        let fill = |b: &mut Vec<Stmt>| array_literals(b, &names(&["t"]), &arrays);
        assert_eq!(passed("    a.Clear()\n    t = 2\n    a.Add(t)\n    a.Add(3)\n", fill), "    a = [2, 3]\n");
        assert_eq!(passed("    a.Clear()\n", fill), "    a = []\n");
        // What is not an array local is left as it is, since a set or a map clears the same way.
        assert_eq!(passed("    s.Clear()\n    s.Add(2)\n", fill), "    s.Clear()\n    s.Add(2)\n");
    }

    #[test]
    fn a_jump_past_the_innermost_loop_labels_the_loop_it_names() {
        let flows: Vec<Flow<Vec<Lx>, Expr>> = vec![Flow::Loop {
            body: vec![Flow::Loop { body: vec![Flow::If { cond: e(ExprKind::Bool(true)), then: vec![Flow::Break(1)], otherwise: vec![] }] }],
        }];
        let body = Emitter::new(HashSet::new(), HashMap::new(), Returns::Plain).body(&flows).unwrap();
        let [Stmt::Labelled { label, looped, .. }] = body.as_slice() else { panic!("{body:?}") };
        assert_eq!(label, "loop1");
        let Stmt::While { body: outer, .. } = looped.as_ref() else { panic!("{looped:?}") };
        // The inner loop's break names another loop, so it is not the inner loop's condition.
        let [Stmt::While { body: inner, .. }] = outer.as_slice() else { panic!("{outer:?}") };
        let [Stmt::If { then, .. }] = inner.as_slice() else { panic!("{inner:?}") };
        assert!(matches!(then.as_slice(), [Stmt::Break { label: Some(l), .. }] if l == "loop1"), "{then:?}");
    }
}

/// Gives each `if` or `match` expression inside `&&` or `||` a `let` of its own before the
/// statement, as a Select node wired into an And or Or node computes its value before them, since
/// loom builds an `if` as a branch, which `&&` and `||` cannot hold. A loop's condition is left, as
/// it is computed again on each pass. `taken` holds every name in lower case, which a new one
/// takes none of.
pub fn choices_before_operators(body: &mut Vec<Stmt>, taken: &mut HashSet<String>) {
    let mut out = Vec::with_capacity(body.len());
    for mut s in std::mem::take(body) {
        let mut lets = Vec::new();
        {
            let mut hoist = |x: &mut Expr| choices_in(x, false, &mut lets, taken);
            match &mut s {
                Stmt::Let { value: Some(value), .. } => hoist(value),
                Stmt::Assign { target, value, .. } | Stmt::Compound { target, value, .. } => {
                    hoist(target);
                    hoist(value);
                }
                Stmt::Return { value: Some(v), .. } => hoist(v),
                Stmt::Expr(x) => hoist(x),
                Stmt::If { cond, .. } => hoist(cond),
                Stmt::Match { value, .. } => hoist(value),
                Stmt::For { items, .. } => hoist(items),
                Stmt::Count { first, last, .. } => {
                    hoist(first);
                    hoist(last);
                }
                _ => {}
            }
        }
        match &mut s {
            Stmt::If { then, otherwise, .. } => {
                choices_before_operators(then, taken);
                choices_before_operators(otherwise, taken);
            }
            Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } => choices_before_operators(body, taken),
            Stmt::Labelled { looped, .. } => {
                if let Stmt::While { body, .. } | Stmt::For { body, .. } | Stmt::Count { body, .. } = looped.as_mut() {
                    choices_before_operators(body, taken);
                }
            }
            Stmt::Match { arms, otherwise, .. } => {
                for (_, b) in arms.iter_mut() {
                    choices_before_operators(b, taken);
                }
                if let Some(b) = otherwise {
                    choices_before_operators(b, taken);
                }
            }
            _ => {}
        }
        out.extend(lets.into_iter().map(|(name, value)| Stmt::Let { name, ty: None, value: Some(value), span: Span::default() }));
        out.push(s);
    }
    *body = out;
}

/// Takes each `if` or `match` out of an operand of `&&` or `||` within an expression, into a new
/// local, outermost last so that each `let` comes after those its value reads. Only the side an
/// `if` chooses is computed, so nothing is taken out of its sides.
fn choices_in(x: &mut Expr, in_operator: bool, lets: &mut Vec<(String, Expr)>, taken: &mut HashSet<String>) {
    let choice = matches!(x.kind, ExprKind::If(..) | ExprKind::Match(..));
    if choice {
        if let ExprKind::If(c, ..) | ExprKind::Match(c, ..) = &mut x.kind {
            choices_in(c, false, lets, taken);
        }
        if in_operator {
            let mut name = "selected".to_string();
            let mut n = 1;
            while taken.contains(&name.to_lowercase()) {
                n += 1;
                name = format!("selected{n}");
            }
            taken.insert(name.to_lowercase());
            let value = std::mem::replace(x, e(ExprKind::Name(name.clone())));
            lets.push((name, value));
        }
        return;
    }
    let mut kids: Vec<(&mut Expr, bool)> = Vec::new();
    match &mut x.kind {
        ExprKind::Binary(op, a, b) => {
            let inside = in_operator || matches!(op, BinaryOp::And | BinaryOp::Or);
            kids.push((a, inside));
            kids.push((b, inside));
        }
        ExprKind::Unary(_, a) | ExprKind::Member(a, _) | ExprKind::Named(_, a) => kids.push((a, in_operator)),
        ExprKind::Index(a, b) => {
            kids.push((a, in_operator));
            kids.push((b, in_operator));
        }
        ExprKind::Call(_, args, _) | ExprKind::ArrayLiteral(args) => kids.extend(args.iter_mut().map(|a| (a, in_operator))),
        ExprKind::Make(_, fields) => kids.extend(fields.iter_mut().map(|(_, v)| (v, in_operator))),
        ExprKind::MapLiteral(entries) => {
            for (k, v) in entries.iter_mut() {
                kids.push((k, in_operator));
                kids.push((v, in_operator));
            }
        }
        ExprKind::Method(o, _, args) => {
            kids.push((o, in_operator));
            kids.extend(args.iter_mut().map(|a| (a, in_operator)));
        }
        _ => {}
    }
    for (y, inside) in kids {
        choices_in(y, inside, lets, taken);
    }
}

/// Every name a body reads, sets or binds, in lower case.
pub fn names(body: &[Stmt]) -> HashSet<String> {
    let mut out = HashSet::new();
    body.iter().for_each(|s| names_in(s, &mut out));
    out
}
