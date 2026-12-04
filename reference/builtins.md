---
title: Built-ins
description: Built-in types, conversions, functions, methods and operators.
sidebar:
  order: 10
tableOfContents:
  maxHeadingLevel: 2
---

<!-- Written by the compiler's tests from packages/loom/src/builtins.rs. Change that, not this. -->

What Loom gives without a class to look in. Each is written from the compiler's own tables, and each example below compiles. The examples use these variables:

```loom prelude
var Alive: bool = true
var Lives: int = 3
var Seed: int64 = 0
var Speed: float = 2.5
var Title: string = "Counter"
var Tag: name = "wood"
var Label: text = "Hello"
var Target: Actor
var Kind: class<Actor>
var Group: ETickingGroup
var Icon: soft<Texture2D>
var Spawns: soft<class<Actor>>
var Items: array<int>
var Seen: set<name>
var Stock: map<string, int>
```

## Plain types

| Type | Is |
| --- | --- |
| `bool` | `true` or `false`. |
| `int` | A 32-bit whole number. |
| `int64` | A 64-bit whole number. |
| `float` | A number with a fraction, held as a double, as Blueprint floats are. |
| `float32` | A number with a fraction, held as a 32-bit float, as many of the engine's are. It is a `float` in every expression; only the variable, parameter or return value declared `float32` is held in 32 bits. |
| `string` | Text to work with. |
| `name` | An identifier, such as a tag, compared quickly. |
| `text` | Text to show a player. |

## Functions

### float

`float(value) -> float`

The value as a `float`. See [Conversions](#conversions) for what it converts.

```loom
fn F() -> float {
    return float(Lives) * Speed
}
```

### int

`int(value) -> int`

The value as an `int`. A `float` loses its fraction, a `string` that does not start with a number gives 0, and an enum gives the number that stands for its value.

```loom
fn F() -> int {
    return int(Speed)
}
```

### string

`string(value) -> string`

The value as a `string`.

```loom
fn F() -> string {
    return "lives: " + string(Lives)
}
```

### name

`name(value) -> name`

The value as a `name`, such as a key made up from strings.

```loom
fn F(id: string) -> name {
    return name("option." + id)
}
```

### text

`text(value) -> text`

The value as `text`, to show a player.

```loom
fn F() -> text {
    return text(Title)
}
```

### nsloctext

`nsloctext(namespace, key, source) -> text`

A localized `text`: its source string, and the namespace and key a translation finds it by, as Unreal's `NSLOCTEXT` gives one and as the editor's localization options on a text set. A string written where a `text` goes is a text no language translates. Each part is written out.

```loom
var Greeting: text = nsloctext("Menu", "Greeting", "Hello")
```

### loctable

`loctable(table, key) -> text`

The `text` of a string table's entry, by the table's id and the entry's key, as Unreal's `LOCTABLE` gives one. Each part is written out.

```loom
var Heading: text = loctable("/Game/UI/ST_Menu.ST_Menu", "Heading")
```

### cast

`cast(value, class) -> the value as class`

The object if it is of the class, and `none` otherwise. With a `class<T>`, the class if it is the class or a subclass of it, and `none` otherwise. The class may be an interface.

With an interface, the object as that interface, or `none` if it doesn't implement it. Call the interface's functions on the result, as [Calls through an interface](/reference/expressions/#calls-through-an-interface) shows.

```loom
fn F(thing: Object) -> Actor {
    return cast(thing, Actor)
}
```

### create_widget

`create_widget(class, [owning_player], name: value...) -> a widget of class`

A new widget of a widget Blueprint's class, owned by `owning_player`, a `PlayerController`, which may be left out for a widget no player owns. A property the class exposes on spawn is given by name after these, as `Name: value`, on the pin the Create Widget node has for it.

```loom
blueprint WBP_Panel : UserWidget at /Game/UI/WBP_Panel

fn Another(player: PlayerController) {
    let panel = create_widget(WBP_Panel)
    panel.AddToViewport(0)
    let owned = create_widget(WBP_Panel, player)
    owned.AddToViewport(1)
}
```

### create_drag_drop

`create_drag_drop(class, name: value...) -> an operation of class`

A new drag and drop operation of a `DragDropOperation` class, as the Create Drag Drop Operation node makes one. Each property the class exposes on spawn, such as the operation's own `DefaultDragVisual`, `Payload`, `Pivot`, `Offset` and `Tag`, is given by name, as `Name: value`, on the pin the node has for it.

```loom
fn Lift(shown: Widget) -> DragDropOperation {
    return create_drag_drop(DragDropOperation, DefaultDragVisual: shown, Tag: "held")
}
```

### add_component

`[actor.]add_component(template, transform, [manual_attachment]) -> a component of template's class`

A new component of the template's class on this actor, or on another as `actor.add_component(...)`, at the transform, relative to the actor. The template is the class, or the class with the fields it sets, as a `component` writes them, and this Blueprint holds it either way. The component is attached to the actor's root unless `manual_attachment`, the Add Component node's Manual Attachment, is `true`.

```loom
fn Grow() {
    let added = add_component(SceneComponent(ComponentTags: ["grown"]), Transform(Location: Vector(X: 0.0, Y: 0.0, Z: 10.0), Rotation: Rotator(Pitch: 0.0, Yaw: 0.0, Roll: 0.0)))
    added.SetVisibility(false, false)
}
```

### format

`format(pattern, name: value...) -> text`

The pattern as `text`, with each `{name}` in it replaced by the value given as `name: value`, as the Format Text node has a pin for each name. Each name in the pattern takes one value, however often it appears, and in any order. The pattern must be written out, since the node's pins come from it. A value is an `int`, `int64`, `float`, `text`, `string`, `name`, `bool`, byte or object. A backtick before a brace, `` `{ ``, writes the brace.

```loom
var Score: int
var Best: int

fn Tally() -> text {
    return format("{Score} of {Best}", Score: Score, Best: Best)
}
```

### get_row

`get_row(table, row_name, row) -> bool`

Whether the data table has a row of that name, setting `row`, a variable of the table's row struct, to it when it has. As an `if`'s condition, the Get Data Table Row node's Row Found and Row Not Found go straight to the `if`'s sides.

```loom
var TagTable: DataTable
var Row: GameplayTagTableRow

fn Describe(tag: name) -> string {
    if get_row(TagTable, tag, Row) {
        return Row.DevComment
    }
    return ""
}
```

### construct

`construct(class, outer) -> an object of class`

A new object of the class, held by `outer`, which it lives as long as. Not for an actor, which is spawned, or a widget Blueprint, which `create_widget` makes.

```loom
fn F(owner: Object) -> HorizontalBox {
    return construct(HorizontalBox, owner)
}
```

### spawn

`spawn(class, transform, [collision], [owner], [scale_method], name: value...) -> an actor of class`

A new actor of the class, spawned at the transform, as the Spawn Actor from Class node does. `collision`, an `ESpawnActorCollisionHandlingMethod`, says what happens where it would collide, `owner` is the actor that owns it, and `scale_method`, an `ESpawnActorScaleMethod`, says how the transform's scale meets its root's. Each left out is as the node has it. A property the class exposes on spawn is given by name after these, as `Name: value`, on the pin the node has for it.

```loom
blueprint BP_Crate : Actor at /Game/Props/BP_Crate

fn Drop(at: Transform) -> BP_Crate {
    return spawn(BP_Crate, at, ESpawnActorCollisionHandlingMethod.AlwaysSpawn)
}
```

### include

`include("file.json")`

A variable's default, read from a JSON file when the Blueprint is compiled: an object as a map, an array as an array. The path is relative to the source file. Only a variable's default can be included.

```loom
var Strings: map<name, string> = include("strings.json")
```

### subsystem

`subsystem(class) -> the subsystem of class`

The engine's subsystem of the class, or in an editor Blueprint, the editor's.

```loom
fn F() -> bool {
    return subsystem(DataDrivenCVarEngineSubsystem) != none
}
```

### load

`load(reference) -> what reference refers to`

Loads what a soft reference refers to, waits until it has, and gives it: from a `soft<T>`, the object, and from a `soft<class<T>>`, the class, as a `class<T>`. It calls `KismetSystemLibrary.LoadAsset_Blocking`, or for a class, `LoadClassAsset_Blocking`.

```loom
fn F() -> class<Actor> {
    return load(Spawns)
}
```

### valid

`valid(reference) -> bool`

Whether a soft reference refers to anything. It calls `KismetSystemLibrary.IsValidSoftObjectReference`, or for a class, `IsValidSoftClassReference`.

```loom
fn F() -> bool {
    return valid(Icon)
}
```

## Conversions

What each conversion takes, and the Blueprint function it calls.

`string()` gives a value to work with, such as to log or to use as a key, and `text()` a value to show a player, as Unreal's FString and FText are. So `string()` of an enum's value is its name, such as `E_Tool::Saw`, as `name()` is, and `text()` is its label, such as `Hand Saw`. Its number as a string is a call of the byte's conversion, `KismetStringLibrary.Conv_ByteToString(value)`.

| Conversion | Of | Calls |
| --- | --- | --- |
| `float()` | `float` | nothing: it is the value itself |
| `float()` | `int` | `KismetMathLibrary.Conv_IntToDouble` |
| `float()` | `string` | `KismetStringLibrary.Conv_StringToDouble` |
| `int()` | `int` | nothing: it is the value itself |
| `int()` | `float` | `KismetMathLibrary.FTrunc` |
| `int()` | a byte | `KismetMathLibrary.Conv_ByteToInt` |
| `int()` | an enum | `KismetMathLibrary.Conv_ByteToInt` |
| `int()` | `string` | `KismetStringLibrary.Conv_StringToInt` |
| `string()` | `string` | nothing: it is the value itself |
| `string()` | `int` | `KismetStringLibrary.Conv_IntToString` |
| `string()` | `int64` | `KismetStringLibrary.Conv_Int64ToString` |
| `string()` | a byte | `KismetStringLibrary.Conv_ByteToString` |
| `string()` | an enum | `KismetNodeHelperLibrary.GetEnumeratorName` (internal), then `KismetStringLibrary.Conv_NameToString` |
| `string()` | `float` | `KismetStringLibrary.Conv_DoubleToString` |
| `string()` | `bool` | `KismetStringLibrary.Conv_BoolToString` |
| `string()` | `name` | `KismetStringLibrary.Conv_NameToString` |
| `string()` | `text` | `KismetTextLibrary.Conv_TextToString` |
| `string()` | an object | `KismetStringLibrary.Conv_ObjectToString` |
| `string()` | `soft<T>` | `KismetSystemLibrary.Conv_SoftObjectReferenceToString` |
| `string()` | `soft<class<T>>` | `KismetSystemLibrary.Conv_SoftClassReferenceToString` |
| `string()` | `class<T>` | `KismetSystemLibrary.Conv_ClassToSoftClassReference` (internal), then `KismetSystemLibrary.Conv_SoftClassReferenceToString` |
| `name()` | `name` | nothing: it is the value itself |
| `name()` | `string` | `KismetStringLibrary.Conv_StringToName` |
| `name()` | an enum | `KismetNodeHelperLibrary.GetEnumeratorName` (internal) |
| `text()` | `text` | nothing: it is the value itself |
| `text()` | `string` | `KismetTextLibrary.Conv_StringToText` |
| `text()` | `int` | `KismetTextLibrary.Conv_IntToText` |
| `text()` | `int64` | `KismetTextLibrary.Conv_Int64ToText` |
| `text()` | `float` | `KismetTextLibrary.Conv_DoubleToText` |
| `text()` | a byte | `KismetTextLibrary.Conv_ByteToText` |
| `text()` | `bool` | `KismetTextLibrary.Conv_BoolToText` |
| `text()` | `name` | `KismetTextLibrary.Conv_NameToText` |
| `text()` | an object | `KismetTextLibrary.Conv_ObjectToText` |
| `text()` | an enum | `KismetNodeHelperLibrary.GetEnumeratorUserFriendlyName` (internal), then `KismetTextLibrary.Conv_StringToText` |

```loom
fn Examples() {
    let shown = string(Lives)
    let rounded = int(Speed)
    let exact = float(Lives)
    let heading = text(Title)
}
```

## Array methods

Items are also read and set with `array[index]`, and walked with `for`. `T` is what the array holds. Each method is a function of `KismetArrayLibrary`, called by its name without `Array_`. One that gives outputs gives them as a call to any function does.

| Method | Gives | Does | Calls |
| --- | --- | --- | --- |
| `Add(NewItem: T)` | `int` | Adds the item at the end, and gives its index. | `KismetArrayLibrary.Array_Add` |
| `AddUnique(NewItem: T)` | `int` | Adds the item at the end unless it's there already, and gives its index, or -1. | `KismetArrayLibrary.Array_AddUnique` |
| `Append(SourceArray: array<T>)` | nothing | Adds every item of the other array at the end, in order. | `KismetArrayLibrary.Array_Append` |
| `Clear()` | nothing | Removes every item. | `KismetArrayLibrary.Array_Clear` |
| `Contains(ItemToFind: T)` | `bool` | Whether the item is in it. | `KismetArrayLibrary.Array_Contains`, pure |
| `Find(ItemToFind: T)` | `int` | The index of the item's first place, or -1. | `KismetArrayLibrary.Array_Find`, pure |
| `Identical(ArrayB: array<T>)` | `bool` | Whether the other array holds the same items in the same order. | `KismetArrayLibrary.Array_Identical`, pure |
| `Insert(NewItem: T, Index: int)` | nothing | Puts the item at the index, moving the ones after it along. | `KismetArrayLibrary.Array_Insert` |
| `IsEmpty()` | `bool` | Whether it holds nothing. | `KismetArrayLibrary.Array_IsEmpty`, pure |
| `IsNotEmpty()` | `bool` | Whether it holds anything. | `KismetArrayLibrary.Array_IsNotEmpty`, pure |
| `IsValidIndex(IndexToTest: int)` | `bool` | Whether the index is one of its items'. | `KismetArrayLibrary.Array_IsValidIndex`, pure |
| `LastIndex()` | `int` | The index of its last item, or -1 if it's empty. | `KismetArrayLibrary.Array_LastIndex`, pure |
| `Length()` | `int` | How many items it holds. | `KismetArrayLibrary.Array_Length`, pure |
| `Random()` | the outputs `OutItem: T, OutIndex: int` | A random item, and its index. | `KismetArrayLibrary.Array_Random`, pure |
| `RandomFromStream(RandomStream: RandomStream)` | the outputs `OutItem: T, OutIndex: int` | A random item, and its index, drawn from the stream. | `KismetArrayLibrary.Array_RandomFromStream`, pure |
| `Remove(IndexToRemove: int)` | nothing | Removes the item at the index, moving the ones after it back. | `KismetArrayLibrary.Array_Remove` |
| `RemoveItem(Item: T)` | `bool` | Removes every copy of the item, and gives whether there was one. | `KismetArrayLibrary.Array_RemoveItem` |
| `Resize(Size: int)` | nothing | Makes it that long, adding zeroed items or dropping the last ones. | `KismetArrayLibrary.Array_Resize` |
| `Reverse()` | nothing | Reverses its order. | `KismetArrayLibrary.Array_Reverse` |
| `Set(Index: int, Item: T, bSizeToFit: bool)` | nothing | Sets the item at the index; with bSizeToFit, grows it to reach an index past its end. | `KismetArrayLibrary.Array_Set` |
| `Shuffle()` | nothing | Puts its items in a random order. | `KismetArrayLibrary.Array_Shuffle` |
| `ShuffleFromStream(RandomStream: RandomStream)` | nothing | Puts its items in a random order, drawn from the stream. | `KismetArrayLibrary.Array_ShuffleFromStream` |
| `Swap(FirstIndex: int, SecondIndex: int)` | nothing | Swaps the items at the two indices. | `KismetArrayLibrary.Array_Swap` |

```loom
fn Examples() {
    Items.Add(4)
    let count = Items.Length()
    let has_four = Items.Contains(4)
    Items.RemoveItem(4)
}
```

## Set methods

A set is walked with `for`. `T` is what the set holds. Each method is a function of `BlueprintSetLibrary`, called by its name without `Set_`. One that gives outputs gives them as a call to any function does.

| Method | Gives | Does | Calls |
| --- | --- | --- | --- |
| `Add(NewItem: T)` | nothing | Adds the item, unless it's there already. | `BlueprintSetLibrary.Set_Add` |
| `AddItems(NewItems: array<T>)` | nothing | Adds each item of the array that isn't there already. | `BlueprintSetLibrary.Set_AddItems` |
| `Clear()` | nothing | Removes every item. | `BlueprintSetLibrary.Set_Clear` |
| `Contains(ItemToFind: T)` | `bool` | Whether the item is in it. | `BlueprintSetLibrary.Set_Contains`, pure |
| `Difference(B: set<T>)` | the outputs `Result: set<T>` | The items of this set that aren't in the other. | `BlueprintSetLibrary.Set_Difference` |
| `GetItemByIndex(Index: int)` | the outputs `Item: T` | The item at the index, in the set's own order. | `BlueprintSetLibrary.Set_GetItemByIndex`, pure |
| `GetLastIndex()` | `int` | The index of its last item, or -1 if it's empty. | `BlueprintSetLibrary.Set_GetLastIndex`, pure |
| `Intersection(B: set<T>)` | the outputs `Result: set<T>` | The items in both sets. | `BlueprintSetLibrary.Set_Intersection` |
| `IsEmpty()` | `bool` | Whether it holds nothing. | `BlueprintSetLibrary.Set_IsEmpty`, pure |
| `IsNotEmpty()` | `bool` | Whether it holds anything. | `BlueprintSetLibrary.Set_IsNotEmpty`, pure |
| `Length()` | `int` | How many items it holds. | `BlueprintSetLibrary.Set_Length`, pure |
| `Remove(Item: T)` | `bool` | Removes the item, and gives whether it was there. | `BlueprintSetLibrary.Set_Remove` |
| `RemoveItems(Items: array<T>)` | nothing | Removes each item of the array. | `BlueprintSetLibrary.Set_RemoveItems` |
| `ToArray()` | the outputs `Result: array<T>` | Its items, as an array. | `BlueprintSetLibrary.Set_ToArray` |
| `Union(B: set<T>)` | the outputs `Result: set<T>` | The items in either set. | `BlueprintSetLibrary.Set_Union` |

```loom
fn Examples() {
    Seen.Add("wood")
    let seen_wood = Seen.Contains("wood")
    let kinds = Seen.Length()
}
```

## Map methods

A value is also read and set with `map[key]`, and a map walked with `for key, value in map`. `K` and `V` are the map's keys' and values' types. Each method is a function of `BlueprintMapLibrary`, called by its name without `Map_`. One that gives outputs gives them as a call to any function does.

| Method | Gives | Does | Calls |
| --- | --- | --- | --- |
| `Add(Key: K, Value: V)` | nothing | Sets the key's value, adding the key if it's new. | `BlueprintMapLibrary.Map_Add` |
| `Clear()` | nothing | Removes every key. | `BlueprintMapLibrary.Map_Clear` |
| `Contains(Key: K)` | `bool` | Whether the key is in it. | `BlueprintMapLibrary.Map_Contains`, pure |
| `Find(Key: K)` | the outputs `Value: V, ReturnValue: bool` | The key's value, and whether the key was there. | `BlueprintMapLibrary.Map_Find`, pure |
| `GetKeyValueByIndex(Index: int)` | the outputs `Key: K, Value: V` | The key and value at the index, in the map's own order. | `BlueprintMapLibrary.Map_GetKeyValueByIndex`, pure |
| `GetLastIndex()` | `int` | The index of its last key, or -1 if it's empty. | `BlueprintMapLibrary.Map_GetLastIndex`, pure |
| `IsEmpty()` | `bool` | Whether it holds nothing. | `BlueprintMapLibrary.Map_IsEmpty`, pure |
| `IsNotEmpty()` | `bool` | Whether it holds anything. | `BlueprintMapLibrary.Map_IsNotEmpty`, pure |
| `Keys()` | the outputs `Keys: array<K>` | Its keys, as an array. | `BlueprintMapLibrary.Map_Keys` |
| `Length()` | `int` | How many keys it holds. | `BlueprintMapLibrary.Map_Length`, pure |
| `Remove(Key: K)` | `bool` | Removes the key and its value, and gives whether it was there. | `BlueprintMapLibrary.Map_Remove` |
| `Values()` | the outputs `Values: array<V>` | Its values, as an array. | `BlueprintMapLibrary.Map_Values` |

```loom
fn Examples() {
    Stock.Add("wood", 3)
    let wood = Stock.Find("wood")
    let has_wood = wood.ReturnValue
    let wood_count = wood.Value
}
```

## Operators

From loosest to tightest. Parentheses group as usual.

1. `||`: or
2. `&&`: and
3. `==` `!=`: equal, not equal
4. `<` `<=` `>` `>=`: less, less or equal, greater, greater or equal
5. `|`: bitwise or
6. `&`: bitwise and
7. `+` `-`: add, subtract
8. `*` `/` `%`: multiply, divide, remainder
9. `-x` `!x`: negate, not

`+=`, `-=` and the other compound assignments aren't on this list: each is a statement that applies an operator and assigns the result. See [Compound assignment](/reference/statements/#compound-assignment).

Both sides of an operator have the same type, and what each operator takes is below. `&&` and `||` compute both sides, so neither may contain a call that does something.

| Operator | Takes | Gives | Calls |
| --- | --- | --- | --- |
| `\|\|` | `bool` | `bool` | `KismetMathLibrary.BooleanOR` |
| `&&` | `bool` | `bool` | `KismetMathLibrary.BooleanAND` |
| `==` | `int` | `bool` | `KismetMathLibrary.EqualEqual_IntInt` |
| `==` | `float` | `bool` | `KismetMathLibrary.EqualEqual_DoubleDouble` |
| `==` | `bool` | `bool` | `KismetMathLibrary.EqualEqual_BoolBool` |
| `==` | `string` | `bool` | `KismetStringLibrary.EqualEqual_StrStr` |
| `==` | `name` | `bool` | `KismetMathLibrary.EqualEqual_NameName` |
| `==` | a byte | `bool` | `KismetMathLibrary.EqualEqual_ByteByte` |
| `==` | an object | `bool` | `KismetMathLibrary.EqualEqual_ObjectObject` |
| `==` | `class<T>` | `bool` | `KismetMathLibrary.EqualEqual_ClassClass` |
| `==` | an enum | `bool` | the editor's enum equality node |
| `!=` | `int` | `bool` | `KismetMathLibrary.NotEqual_IntInt` |
| `!=` | `float` | `bool` | `KismetMathLibrary.NotEqual_DoubleDouble` |
| `!=` | `bool` | `bool` | `KismetMathLibrary.NotEqual_BoolBool` |
| `!=` | `string` | `bool` | `KismetStringLibrary.NotEqual_StrStr` |
| `!=` | `name` | `bool` | `KismetMathLibrary.NotEqual_NameName` |
| `!=` | a byte | `bool` | `KismetMathLibrary.NotEqual_ByteByte` |
| `!=` | an object | `bool` | `KismetMathLibrary.NotEqual_ObjectObject` |
| `!=` | `class<T>` | `bool` | `KismetMathLibrary.NotEqual_ClassClass` |
| `!=` | an enum | `bool` | the editor's enum equality node |
| `<` | `int` | `bool` | `KismetMathLibrary.Less_IntInt` |
| `<` | `float` | `bool` | `KismetMathLibrary.Less_DoubleDouble` |
| `<=` | `int` | `bool` | `KismetMathLibrary.LessEqual_IntInt` |
| `<=` | `float` | `bool` | `KismetMathLibrary.LessEqual_DoubleDouble` |
| `>` | `int` | `bool` | `KismetMathLibrary.Greater_IntInt` |
| `>` | `float` | `bool` | `KismetMathLibrary.Greater_DoubleDouble` |
| `>=` | `int` | `bool` | `KismetMathLibrary.GreaterEqual_IntInt` |
| `>=` | `float` | `bool` | `KismetMathLibrary.GreaterEqual_DoubleDouble` |
| `\|` | `int` | `int` | `KismetMathLibrary.Or_IntInt` |
| `&` | `int` | `int` | `KismetMathLibrary.And_IntInt` |
| `+` | `int` | `int` | `KismetMathLibrary.Add_IntInt` |
| `+` | `float` | `float` | `KismetMathLibrary.Add_DoubleDouble` |
| `+` | `string` | `string` | `KismetStringLibrary.Concat_StrStr` |
| `-` | `int` | `int` | `KismetMathLibrary.Subtract_IntInt` |
| `-` | `float` | `float` | `KismetMathLibrary.Subtract_DoubleDouble` |
| `*` | `int` | `int` | `KismetMathLibrary.Multiply_IntInt` |
| `*` | `float` | `float` | `KismetMathLibrary.Multiply_DoubleDouble` |
| `/` | `int` | `int` | `KismetMathLibrary.Divide_IntInt` |
| `/` | `float` | `float` | `KismetMathLibrary.Divide_DoubleDouble` |
| `%` | `int` | `int` | `KismetMathLibrary.Percent_IntInt` |
| `%` | `float` | `float` | `KismetMathLibrary.Percent_FloatFloat` |
| `-x` | `int` | `int` | `KismetMathLibrary.Subtract_IntInt`, as `0 - x` |
| `-x` | `float` | `float` | `KismetMathLibrary.Subtract_DoubleDouble`, as `0 - x` |
| `!x` | `bool` | `bool` | `KismetMathLibrary.Not_PreBool` |

```loom
fn Examples() {
    let playing = Alive && Lives > 0
    let doubled = Speed * 2.0
    let greeting = Title + "!"
    let aimed = Target != none
}
```
