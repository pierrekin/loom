//! The names loom's build gives what it makes, which a source cannot write since they start with
//! [`RESERVED_PREFIX`]. The build makes them here, and the lifter reads a Blueprint loom built
//! back through the same functions, so the two cannot drift apart.

use crate::syntax::RESERVED_PREFIX;

/// What starts the name of an `on` handler's function.
const ON: &str = "On_";
/// What starts the names of a waiting custom event's variables.
const EVENT: &str = "Event_";
/// What starts the name of the local that holds an out parameter.
const OUT: &str = "Out_";
const CANVAS: &str = "Canvas";
/// What starts the name of the local a counted `for` keeps its counter in.
const COUNTER: &str = "For_";

/// The function `on event` is built into.
pub fn event_function(event: &str) -> String {
    format!("{RESERVED_PREFIX}{ON}{event}")
}

/// The function `on component.dispatcher` is built into.
pub fn bound_function(component: &str, dispatcher: &str) -> String {
    format!("{RESERVED_PREFIX}{ON}{component}_{dispatcher}")
}

/// What starts the name of the function a handler of an event node is built into.
const ON_NODE: &str = "OnNode_";

/// The function the `index`th handler of the event node `node` in a source, from 0, is built into,
/// as `on InputKey(...).Pressed` is.
pub fn node_function(node: &str, index: usize) -> String {
    format!("{RESERVED_PREFIX}{ON_NODE}{node}_{index}")
}

/// The event node a handler's function handles, and which of its handlers it is, from the
/// function's name, when [`node_function`] named it.
pub fn node_handled(function: &str) -> Option<(&str, usize)> {
    let (node, index) = function.strip_prefix(RESERVED_PREFIX)?.strip_prefix(ON_NODE)?.rsplit_once('_')?;
    Some((node, index.parse().ok()?))
}

/// The event an `on` handler's function handles, from the function's name. A bound handler's
/// function has the same shape, so this is its component and dispatcher, joined.
pub fn handled_event(function: &str) -> Option<&str> {
    function.strip_prefix(RESERVED_PREFIX)?.strip_prefix(ON)
}

/// The variable of the Blueprint that holds a local of a handler that waits, which is built into
/// the event graph, where a local cannot live. `handler` is the handler's function, as
/// [`event_function`] or [`bound_function`] name it, or a custom event's own name.
pub fn waiting_variable(handler: &str, local: &str) -> String {
    let prefix = if handler.starts_with(RESERVED_PREFIX) { handler.to_string() } else { format!("{RESERVED_PREFIX}{EVENT}{handler}") };
    format!("{prefix}_{local}")
}

/// The local a variable of the Blueprint holds for the waiting handler of `event`, the event's
/// or the custom event's name, when it holds one.
pub fn waiting_local<'v>(variable: &'v str, event: &str) -> Option<&'v str> {
    [event_function(event), format!("{RESERVED_PREFIX}{EVENT}{event}")]
        .iter()
        .find_map(|prefix| variable.strip_prefix(prefix.as_str())?.strip_prefix('_'))
}

/// The local that holds an `out` parameter while the function runs. It is not named after the
/// parameter, since the result node's pin of that name is a property of the function too.
pub fn out_local(param: &str) -> String {
    format!("{RESERVED_PREFIX}{OUT}{param}")
}

/// The out parameter a local holds, when it is one [`out_local`] names.
pub fn out_param(local: &str) -> Option<&str> {
    local.strip_prefix(RESERVED_PREFIX)?.strip_prefix(OUT)
}

/// The local `for name in first..last` keeps its count in, named for the counter, so lifting what
/// the build made reads the loop back by it.
pub fn counter(name: &str) -> String {
    format!("{RESERVED_PREFIX}{COUNTER}{name}")
}

/// The counter a local holds, when it is one [`counter`] names, or a waiting handler's variable
/// that holds one: `Loom_Event_Pulse_Loom_For_row` holds `row`.
pub fn counted(local: &str) -> Option<&str> {
    let marker = format!("{RESERVED_PREFIX}{COUNTER}");
    let at = local.rfind(&marker)?;
    (at == 0 || local[..at].ends_with('_')).then(|| &local[at + marker.len()..]).filter(|n| !n.is_empty())
}

/// A widget Blueprint's root canvas.
pub fn canvas() -> String {
    format!("{RESERVED_PREFIX}{CANVAS}")
}

/// What the build keeps in a local of its own, which names it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Local {
    /// A struct built a field at a time.
    Struct,
    /// A `for`'s index, from 0, stepped at the end of each pass.
    Index,
    Target,
    /// An `if` expression's value.
    If,
    /// A `match` expression's value.
    Match,
    /// Whether `get_row` found the row, where it is a value rather than an `if`'s condition.
    Found,
    /// An array literal passed where a value is wanted.
    Array,
    /// An array literal passed where a set is wanted.
    Set,
    /// A map literal passed where a value is wanted, which starts out empty.
    Map,
    Value,
}

impl Local {
    const ALL: [Local; 10] = [Local::Struct, Local::Index, Local::Target, Local::If, Local::Match, Local::Found, Local::Array, Local::Set, Local::Map, Local::Value];

    fn word(self) -> &'static str {
        match self {
            Local::Struct => "Struct",
            Local::Index => "Index",
            Local::Target => "Target",
            Local::If => "If",
            Local::Match => "Match",
            Local::Found => "Found",
            Local::Array => "Array",
            Local::Set => "Set",
            Local::Map => "Map",
            Local::Value => "Value",
        }
    }

    /// The `n`th local of its kind in a graph.
    pub fn name(self, n: usize) -> String {
        format!("{RESERVED_PREFIX}{}{n}", self.word())
    }

    /// The kind of local a name is, when the build made it.
    pub fn of(name: &str) -> Option<Local> {
        let rest = name.strip_prefix(RESERVED_PREFIX)?;
        let word = rest.trim_end_matches(|c: char| c.is_ascii_digit());
        if word.len() == rest.len() {
            return None;
        }
        Local::ALL.into_iter().find(|l| l.word() == word)
    }

    /// The kind of local a name ends with, as a waiting handler's variable ends with the local it
    /// holds: `Loom_Event_Pulse_Loom_Index3` holds an index.
    pub fn trailing(name: &str) -> Option<Local> {
        let at = name.rfind(&format!("_{RESERVED_PREFIX}"))?;
        Local::of(&name[at + 1..])
    }

    /// A name for it in a source, which says what it holds: `value`. A `for`'s index is
    /// `arrayIndex`, as For Each's is, which does the same.
    pub fn readable(self) -> String {
        if self == Local::Index {
            return "arrayIndex".to_string();
        }
        let word = self.word();
        word[..1].to_ascii_lowercase() + &word[1..]
    }
}

/// The name of the alias a data table row is read through, in the `if` that reads it.
pub fn row() -> String {
    format!("{RESERVED_PREFIX}Row")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_name_reads_back_as_what_it_was_made_from() {
        assert_eq!(handled_event(&event_function("ReceiveBeginPlay")), Some("ReceiveBeginPlay"));
        assert_eq!(handled_event(&bound_function("Button", "OnClicked")), Some("Button_OnClicked"));
        assert_eq!(out_param(&out_local("Result")), Some("Result"));
        assert_eq!(Local::of(&Local::Index.name(12)), Some(Local::Index));
        assert_eq!(Local::of(&canvas()), None);
        assert_eq!(Local::Index.readable(), "arrayIndex");
        assert_eq!(Local::Value.readable(), "value");
        assert_eq!(Local::trailing(&waiting_variable("Pulse", &Local::Index.name(3))), Some(Local::Index));
        assert_eq!(counted(&counter("row")), Some("row"));
        assert_eq!(counted(&waiting_variable("Pulse", &counter("row"))), Some("row"));
        assert_eq!(counted("Ammo_For_row"), None);
        assert_eq!(Local::trailing(&waiting_variable("Pulse", "count")), None);
    }

    #[test]
    fn a_waiting_handlers_variables_read_back_as_its_locals() {
        // A variable reads as a local of any event its name starts with, so of two such events the
        // lifter takes the longer.
        let event = waiting_variable(&event_function("InpActEvt_Ctrl_C"), "count");
        assert_eq!(waiting_local(&event, "InpActEvt_Ctrl_C"), Some("count"));
        assert_eq!(waiting_local(&event, "InpActEvt_Ctrl"), Some("C_count"));
        let custom = waiting_variable("Pulse", &Local::Index.name(3));
        assert_eq!(waiting_local(&custom, "Pulse"), Some("Loom_Index3"));
        assert_eq!(waiting_local(&custom, "Other"), None);
    }
}
