---
title: Members
description: A Blueprint's variables, functions, dispatchers and components.
sidebar:
  order: 3
---

## Variables

`var Name: Type` declares a variable of the Blueprint. `= value` gives its default, which must be a
literal.

```loom
var Count: int
var Speed: float = 1.5
var Names: array<string> = ["a", "b"]
var Stock: map<string, int> = {"wood": 3, "stone": 4}
var Empty: map<string, int> = {}
var Tint: LinearColor = "#ff8800"
var Start: Vector2D = Vector2D(X: 1.0, Y: 2.0)
```

A colour is written as a `"#rrggbb"` or `"#rrggbbaa"` string, as a colour picker shows it.

`private var` is a variable only this Blueprint can read or set, as the editor's Private box
makes it. Other Blueprints, its children included, can't reach it.

```loom
private var Seed: int = 7
```

`editable` shows a variable in the editor's Details panel, where each instance can set it.

```loom
// Who this spawner is, in the level.
editable var Id: string = ""
```

`spawn` gives a variable a pin of its own on the node that makes an object of the Blueprint, as
the editor's Expose on Spawn box does: `spawn()` makes an actor, `create_widget()` a widget, and
each takes the variable by name after its other arguments. Each instance must be able to set
it, so it is `editable` too: `editable spawn var`.

```loom
editable spawn var Speed: float = 1.0

fn Twin(at: Transform) -> Example {
    return spawn(Example, at, Speed: Speed * 2.0)
}
```

A `readonly var` is one no function or handler may set, as the editor's Blueprint Read Only box
makes it. Its default, and its value given at spawn, are what it holds.

```loom
editable spawn readonly var Owner: Actor
readonly var Limit: int = 3
```

A `transient var` is one whose value is never saved, as the editor's Transient box makes it. Each
object starts from its default, and a value set on one is gone when it is loaded again.
`transient` comes after any `readonly`.

```loom
transient var Cache: int
editable readonly transient var Seed: int = 7
```

## Functions

`fn Name(params) -> Type { ... }` declares a function. Leave out `-> Type` for one that returns
nothing.

```loom
fn Square(x: int) -> int {
    return x * x
}

fn Reset() {
}
```

A parameter marked `ref` is the caller's own variable, not a copy of its value, so the function can
change it. Its argument must be a variable, or a field of one.

```loom
var Items: array<int>

fn Push(xs: ref array<int>, n: int) {
    xs.Add(n)
}

fn Fill() {
    Push(Items, 1)
}
```

A `ref` parameter takes a variable of a subclass's type, such as an `array<Pawn>` for a
`ref array<Actor>`, only when the function doesn't add to it or set it. A `ref` parameter of an
engine function or of another Blueprint's function takes exactly its type.

```loom error="puts values into items"
var Pawns: array<Pawn>

fn Gather(items: ref array<Actor>, a: Actor) {
    items.Add(a)
}

fn F(a: Actor) {
    Gather(Pawns, a)
}
```

A parameter marked `const ref` is passed by reference too, as the editor's Const box beside
Pass-by-Reference makes it, but the function may not change it. A call passes it as it passes a
value, so its argument may be any value, not only a variable.

```loom
fn Label(name: const ref string) -> string {
    return name + "!"
}

fn Greet() -> string {
    return Label("hello")
}
```

```loom error="is a parameter and cannot be assigned"
fn Clear(name: const ref string) {
    name = ""
}
```

### Outputs

A parameter marked `out` is an output of the function, as an output added in the Details panel
is: a pin on the function's return node beside its return value, so a function can give back
several values. A call does not pass it. The body assigns it as it would a local, and may read it
back, and it starts at its type's zero on every call. Every `return`, and the end of the body,
gives back each output as it is then.

A call to a function with outputs gives them as its outputs, read by name after `let`, as a call to
an [engine function with several outputs](/reference/expressions/#calls) is. A function that
returns a value too gives it as `ReturnValue`.

```loom
fn Lookup(key: string, out found: bool, out value: int) {
    found = false
    value = 0
    if key == "a" {
        found = true
        value = 1
    }
}

fn Use() -> int {
    let r = Lookup("a")
    if r.found {
        return r.value
    }
    return 0
}

pure fn Divide(n: int, by: int, out remainder: int) -> int {
    remainder = n % by
    return n / by
}

fn Halves(n: int) -> int {
    let d = Divide(n, 2)
    return d.ReturnValue + d.remainder
}
```

An `out` parameter may come anywhere in the list, and a call passes the other parameters in their
order. Called as a statement, the function's outputs are dropped. A `pure fn` may have outputs,
and assigning them changes nothing outside it.

An argument for an output is refused, and so is an output that is a `ref` or has a default, since a
call neither passes nor gives it:

```loom error="which a call does not pass"
fn Lookup(key: string, out found: bool) {
    found = key == "a"
}

fn Use() {
    Lookup("a", true)
}
```

```loom error="is an output, which the function gives, so it cannot be ref"
fn Take(out xs: ref array<int>) {
}
```

```loom error="is an output, which a call does not pass, so it has no default"
fn Count(out n: int = 1) {
}
```

The outputs are read one by one, so a call with outputs cannot go where one value is:

```loom error="pick one by name"
fn Lookup(key: string, out found: bool, out value: int) {
    found = key == "a"
}

fn Use() -> bool {
    return Lookup("a")
}
```

Only a function has outputs, and an [interface's function](/reference/#declaring-an-interface),
whose handler sets them. An event's handler gives back its `-> Type` alone, and a dispatcher gives
nothing back:

```loom error="cannot be out"
on ReceiveTick(out dt: float) {
}
```

```loom error="cannot be out"
dispatcher Scored(out points: int)
```

### Defaults

A parameter can have a default, `= value`, which a call that leaves it out gives it, as a
function's input set in the Details panel does. The value is written out, as a variable's default
is. Only the last parameters can be left out, so every parameter after one with a default has one
too, and a `ref` parameter has none.

```loom
fn Hit(amount: int, times: int = 1, label: string = "hit") -> int {
    return amount * times
}

fn Combo() -> int {
    return Hit(5) + Hit(5, 3)
}
```

```loom error="comes after a parameter with a default"
fn Hit(times: int = 1, amount: int) {
}
```

### Pure functions

`pure fn` makes a pure function, as the Details panel's Pure does: its node has no exec pins, and
it runs each time its value is read. Since it runs whenever it's read, it changes nothing outside
itself. It may change its own locals, and call other pure functions.

```loom
var Width: int = 4
var Height: int = 3

pure fn Area() -> int {
    return Width * Height
}

fn Report() -> string {
    return "area " + string(Area())
}
```

A pure function that assigns a variable, changes a member's array, or calls a function that isn't
pure is refused:

```loom error="this assigns what is outside it"
var Reads: int = 0

pure fn Area() -> int {
    Reads += 1
    return 12
}
```

`pure mut fn` allows it, as Blueprint does. It makes the change again each time the value is read.

```loom
var Reads: int = 0

pure mut fn Area() -> int {
    Reads += 1
    return 12
}
```

### Const functions

`const fn` makes a const function, as the Details panel's Const does: it can be called where the
Blueprint is only read, such as from a widget's `OnPaint`, so it changes none of the Blueprint's
variables and calls only its other const functions. `const` goes after `pure`, as `pure const fn`.

```loom
blueprint WBP_Frame : UserWidget at /Game/UI/WBP_Frame

widget Label: TextBlock(Text: "Hello")
var Ink: LinearColor = "#ffcc00"

const fn Corner() -> Vector2D {
    return SlateBlueprintLibrary.GetLocalSize(GetCachedGeometry())
}

on OnPaint(context: ref PaintContext) {
    WidgetBlueprintLibrary.DrawLine(context, Vector2D(X: 0, Y: 0), Corner(), Ink, true, 2.0)
}
```

A const function that assigns one of the Blueprint's variables is refused, and so is a const
function or `OnPaint` that calls a function that isn't const:

```loom error="so it changes none of the Blueprint's variables"
var Reads: int = 0

const fn Count() -> int {
    Reads = Reads + 1
    return Reads
}
```

```loom error="write `const fn Corner`"
blueprint WBP_Frame : UserWidget at /Game/UI/WBP_Frame

widget Label: TextBlock(Text: "Hello")
var Ink: LinearColor = "#ffcc00"

fn Corner() -> Vector2D {
    return SlateBlueprintLibrary.GetLocalSize(GetCachedGeometry())
}

on OnPaint(context: ref PaintContext) {
    WidgetBlueprintLibrary.DrawLine(context, Vector2D(X: 0, Y: 0), Corner(), Ink, true, 2.0)
}
```

### Private and protected

`private` before `fn` lets only this Blueprint call the function, and `protected` lets this
Blueprint and the Blueprints that derive from it call it, as the Details panel's Access Specifier
does. Either comes before `pure`: `private pure fn`.

```loom program="access"
blueprint BP_Lock : Actor at /Game/Locks/BP_Lock

var Code: int = 1234

private pure fn Matches(guess: int) -> bool {
    return guess == Code
}

protected fn Reset() {
    Code = 0
}

fn Try(guess: int) -> bool {
    return Matches(guess)
}
```

```loom program="access"
blueprint BP_TimeLock : BP_Lock at /Game/Locks/BP_TimeLock

fn Expire() {
    Reset()
}
```

Another Blueprint's call to a private function is refused:

```loom program="calls"
blueprint BP_Lock : Actor at /Game/Locks/BP_Lock

private pure fn Matches(guess: int) -> bool {
    return guess == 1234
}
```

```loom program="calls" error="Matches is private to BP_Lock"
blueprint BP_Door : Actor at /Game/Locks/BP_Door

fn Open(lock: BP_Lock) -> bool {
    return lock.Matches(1)
}
```

## Categories

`category "Name"` lists every function of the Blueprint under that category in the editor's
palette. `|` nests one category in another.

```loom
category "Tools|Counting"

fn Count() -> int {
    return 3
}
```

## Dispatchers

`dispatcher Name(params)` declares an event dispatcher. Functions are
[bound to it](/reference/events/#binding-a-dispatcher), and `Name.broadcast(args)` calls everything
bound to it. It can pass a [delegate](/reference/types/#delegates), which a function bound to it
takes as a parameter. A parameter it passes by const reference is written `const ref`, and a function
bound to it takes it the same way.

```loom
dispatcher Scored(points: int)

fn Win() {
    Scored.broadcast(100)
}
```

## Components

`component Name: Class(field: value, ...)` builds the Blueprint with a component, with its fields
set as [values saved with it](#what-a-value-can-set). Only an actor's Blueprint has components.

```loom
component Sound: AudioComponent(bAutoActivate: false)
component Root: SceneComponent

fn Play() {
    Sound.Play(0.0)
}
```

### Components under components

`in Parent` hangs a scene component under another of the Blueprint's scene components declared
before it, as dropping it onto that one in the Components panel does. Without it, a scene
component goes under the editor's default root when the source declares
`component DefaultSceneRoot: SceneComponent`, and is a root of its own otherwise. The components
are built in the order the source writes them.

```loom
component Root: SceneComponent
component Lamp: StaticMeshComponent
component Bulb: PointLightComponent in Lamp
component Glow: SpotLightComponent in Lamp
```

### A field of the object a field holds

A component's class may make an object inside it for one of its fields, as a dynamic mesh
component makes the mesh its `MeshObject` holds. `Field.Name: value` sets a field of that object,
where it lies in the component, as expanding the field in the Details panel does. It makes no new
object, and the object's other fields keep what the class gives them. The path can go on into a
struct's fields, and `default Component.Field.Name = value` does the same for an inherited
component.

```loom
component Mesh: DynamicMeshComponent(MeshObject.bEnableMeshGenerator: true)
```

The build fails if the field holds no object of the component's own.

### A Niagara component's user parameters

A Niagara component's `TemplateParameterOverrides` are the user parameters of the system in its
`Asset`. They are written as a struct named after the system, whose fields are its user
parameters by the names the Details panel shows. Only the parameters named are set; the rest
keep the system's values.

```text
component Sparks: NiagaraComponent(Asset: /Game/FX/NS_Sparks.NS_Sparks, TemplateParameterOverrides: NS_Sparks(Rate: 2.5, Tint: LinearColor(R: 1.0, G: 0.25, B: 0.0, A: 1.0)))
```

A float parameter is a `float`, an int an `int` and a bool a `bool`. A vector, a colour or a
quaternion is the Blueprint struct of the same shape, such as `Vector` for a `Vector3f`. An enum
or an object parameter is a value of that enum or class. A data interface, such as a curve, is
an object the component owns for the parameter, written as its class with the fields it sets:
`Curve: NiagaraDataInterfaceCurve(bUseLUT: true)`.

The parameters are checked against the system as the project's types last saw it, which a build
in the editor saves when it loads the system.

## Class defaults

`default Name = value` gives a property the parent class declares this Blueprint's own default, as
the Class Defaults panel does. The name can go on into a struct's fields. A property hidden from
Blueprints, which code cannot reach, can be given a default too, as
[any saved property](#what-a-value-can-set) can.

```loom
default InitialLifeSpan = 5.0
default Tags = ["pickup", "small"]
default PrimaryActorTick.bTickEvenWhenPaused = true
```

```loom error="hidden from Blueprints"
fn F(other: Actor) -> bool {
    return other.PrimaryActorTick.bTickEvenWhenPaused
}
```

`default Name = Class.Name` copies another class's default for the same property, whole, with any
fields no literal can reach.

```loom program="pickups"
blueprint BP_Pickup : Actor at /Game/Pickups/BP_Pickup

default Tags = ["pickup"]
```

```loom program="pickups"
blueprint BP_Coin : Actor at /Game/Pickups/BP_Coin

default Tags = BP_Pickup.Tags
```

### Inherited components

A component the parent class makes, whether its C++ class or a Blueprint it derives from, is
given this Blueprint's own values with `default Component.Field = value`, as the Details panel
sets them with the inherited component selected. The name can go on into a struct's fields.

```loom program="lamps"
blueprint BP_Lamp : Actor at /Game/Lamps/BP_Lamp

component Bulb: StaticMeshComponent
```

```loom program="lamps"
blueprint BP_TallLamp : BP_Lamp at /Game/Lamps/BP_TallLamp

default Bulb.RelativeLocation.Z = 120.0
default Bulb.CastShadow = false
```

### What a value can set

A `default`, a component's fields and a widget's fields can set any property that is saved with
the asset, whether or not the Details panel shows it, such as a C++ class's private variable.
That is what anyone could set by changing the property's declaration to show it in the editor,
whether in a header, the engine's source or a game's class dump. A property that isn't saved, such
as one marked `Transient`, never reaches the game, so no literal can set it.

A C++ field that holds a fixed number of items is set as an array of at most that many. A C++
integer of a width Blueprints lack, such as `uint16`, takes only a number that fits it.

A struct written out for a component's or a widget's field sets the fields it gives, as editing
them one at a time in the Details panel does, and leaves the rest as the class has them: a text
block's `Font: SlateFontInfo(Size: 16)` changes its size and keeps its typeface. A variable's
default is the whole struct, each field left out at its zero.

Code reaches less: only what Blueprints can see.

## Class settings

`setting Name = value` sets a property of the Blueprint asset itself, as the Class Settings panel
does, which the compile copies into the class it makes. A widget Blueprint's
`bCanCallInitializedWithoutPlayerContext` lets the widget be initialized with no player.

```loom
blueprint WBP_Badge : UserWidget at /Game/UI/WBP_Badge

setting bCanCallInitializedWithoutPlayerContext = true
```

## Names

A name that starts with `Loom_` is kept for the ones loom makes itself, such as the functions that
handle events and the variables that hold values between nodes. A variable, function, parameter,
dispatcher, component, widget or local may not start with it.

```loom error="loom keeps for names it makes itself"
var Loom_Count: int
```
