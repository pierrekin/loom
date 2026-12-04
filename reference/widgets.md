---
title: Widgets
description: Widget Blueprints and their trees.
sidebar:
  order: 7
---

A Blueprint whose parent is `UserWidget` is a widget Blueprint. `widget Name: Class` adds a widget
to its tree, and each widget is a variable of the Blueprint.

## Placing widgets

`at x y size w h` places a widget on the tree's root canvas, which the first widget placed makes. A
widget with no place is the tree's root, and then it is the only widget. A widget Blueprint with no
widgets has no root, as a new one in the editor has none.

`canvas` makes the root canvas with no widget placed on it, as a tree whose only widget is that
canvas has. With widgets placed, the first already makes it, and no widget can be the root.

```loom
blueprint WBP_Empty : UserWidget at /Game/UI/WBP_Empty

canvas
```

```loom
blueprint WBP_Score : UserWidget at /Game/UI/WBP_Score

widget Score: TextBlock(Text: "0", ColorAndOpacity: "#ffcc00") at 20 20 size 200 40
widget Picture: Image at 20 80 size 160 100

fn Show(points: int) {
    Score.SetText(text(points))
}
```

```loom
blueprint WBP_Title : UserWidget at /Game/UI/WBP_Title

widget Title: TextBlock(Text: "Hello")
```

## Widgets inside widgets

A widget that holds others, such as a button or a box, holds them in a block after it. The
widgets in the block are its children, in order, and a button, a size box or any other widget that
holds one widget takes only one. `slot(field: value, ...)` sets the fields of the slot its parent
holds it in, such as its padding and its alignment, which depend on the parent: a child of a
button is held by a `ButtonSlot`, and a child of a horizontal box by a `HorizontalBoxSlot`.

```loom
blueprint WBP_Toggle : UserWidget at /Game/UI/WBP_Toggle

widget Toggle: Button {
    widget Row: HorizontalBox slot(Padding: Margin(Left: 4, Top: 2, Right: 4, Bottom: 2)) {
        widget Icon: Image(ColorAndOpacity: "#dfc07d") slot(VerticalAlignment: EVerticalAlignment.VAlign_Center)
        widget Label: TextBlock(Text: "Show") slot(Padding: Margin(Left: 6))
    }
}
```

## Widgets in a named slot

A widget Blueprint with a `NamedSlot` in its tree leaves that slot for whoever uses it to fill, as
the designer does when a widget is dropped on the slot. `slot Name { ... }` in a block of a widget
of that class puts one widget in its named slot `Name`, with any widgets inside it.

```loom program="frame"
blueprint WBP_Frame : UserWidget at /Game/UI/WBP_Frame

widget Border: Border {
    widget Body: NamedSlot
}
```

```loom program="frame"
blueprint WBP_Panel : UserWidget at /Game/UI/WBP_Panel

widget Frame: WBP_Frame {
    slot Body {
        widget Rows: VerticalBox {
            widget Title: TextBlock(Text: "Stock")
        }
    }
}
```

A named slot holds one widget, and no slot object holds it, so it takes no `slot(...)` fields.

## Bindings

`bind(field: Source, ...)` binds a widget's field to what it reads its value from each time it
draws, as the Details panel's Bind does. The source is a pure function of the Blueprint that takes
nothing and returns the field's value, or a variable, or a path through a variable's fields. Only a
field the widget's class makes bindable can be bound, such as a text block's `Text` or a widget's
`ToolTipWidget` and `Visibility`.

An event the widget's class makes bindable, such as a border's `OnMouseButtonDownEvent`, is bound
the same way, as the Details panel's Events do. Its source is a function of the Blueprint that
takes and returns what the event passes it, `fn Pressed(MyGeometry: Geometry, MouseEvent: const ref
PointerEvent) -> EventReply`, which the widget calls each time the event happens.

```loom
blueprint WBP_Score : UserWidget at /Game/UI/WBP_Score

var Shown: ESlateVisibility

widget Score: TextBlock bind(Text: ScoreText, Visibility: Shown)

pure fn ScoreText() -> text {
    return text("Score")
}
```

## Animations

`animation Name(field: value, ...) { ... }` is an animation of the widget Blueprint, as the
editor's Animations panel makes one, and a variable of it to play, as `PlayAnimation` does. It is
written as Unreal holds it: a movie scene, whose fields, such as its `PlaybackRange`, are given
first, and in its block a track for each property of a widget it animates,
`track Widget: Class(field: value, ...) { ... }`, holding a section for each of the track's
sections, `section Class(field: value, ...)`. Each sets its fields as the Details panel does, and
leaves the rest as a new one has them. A section's keys are its channels' fields, such as a float
section's `FloatCurve`, each key's time a frame at the curve's `TickResolution`, which is 60000
frames a second unless given. A frame range is written as Unreal writes one in text, each bound
`Inclusive`, `Exclusive` or `Open`, then its frame.

```loom
blueprint WBP_Warning : UserWidget at /Game/UI/WBP_Warning

widget Sign: Image at 20 20 size 64 64

animation Blink(PlaybackRange: "Inclusive:0:Exclusive:60000") {
    track Sign: MovieSceneFloatTrack(PropertyBinding: MovieScenePropertyBinding(PropertyName: "RenderOpacity", PropertyPath: "RenderOpacity")) {
        section MovieSceneFloatSection(SectionRange: "Inclusive:0:Inclusive:60000", FloatCurve: MovieSceneFloatChannel(Times: [FrameNumber(Value: 0), FrameNumber(Value: 30000), FrameNumber(Value: 60000)], Values: [MovieSceneFloatValue(Value: 1.0, InterpMode: ERichCurveInterpMode.RCIM_Cubic), MovieSceneFloatValue(Value: 0.0, InterpMode: ERichCurveInterpMode.RCIM_Cubic), MovieSceneFloatValue(Value: 1.0, InterpMode: ERichCurveInterpMode.RCIM_Cubic)]))
    }
}

fn Warn() {
    PlayAnimation(Blink, 0.0, 3, EUMGSequencePlayMode.Forward, 1.0, false)
}
```

A track is of a widget of the tree:

```loom error="no widget of the tree"
blueprint WBP_Warning : UserWidget at /Game/UI/WBP_Warning

widget Sign: Image at 20 20 size 64 64

animation Blink {
    track Missing: MovieSceneFloatTrack {
    }
}
```

## Creating a widget

`create_widget(Class)` makes a widget of one of them.

```loom program="hud"
blueprint WBP_Hud : UserWidget at /Game/UI/WBP_Hud

widget Label: TextBlock at 0 0 size 200 40
```

```loom program="hud"
blueprint BP_ShowHud : Actor at /Game/UI/BP_ShowHud

on ReceiveBeginPlay {
    let hud = create_widget(WBP_Hud)
    hud.AddToViewport(10)
}
```
