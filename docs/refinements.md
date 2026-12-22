# Refinements after 1.0.3

Notes from Windows testing on a multi-display desk. Order is the order they were built.

## 1. Fold does not unfold — bug

A folded memo (the title bar, “Fold memo” / “Unfold memo”) stays folded. Moving onto the bar to press Unfold does not open it.

Hovering a folded memo was recorded as an editing hold, the same hold used when the body of the bar is clicked so it stays open. The fold button, while that hold is set, only clears the hold and leaves `collapsed` true. Because the pointer has to enter the memo to reach the button, every attempt arms the hold again and Unfold never runs.

Hover may still peek the memo open. A click on the bar body, or focus in a text field, may still hold it open. The fold button itself always toggles the saved folded state.

## 2. A memo can sit off the screen

A resized or snapped memo can end with most of its window outside the work area. The edge that left the screen is then hard to find.

When the memo card crosses a screen edge, a 20px semi-transparent gradient is painted on that window, starting at the screen edge and fading into the window. The shadow gutter can sit past the edge without a cue. The cue follows the window as it moves.

With window snapping on, a memo whose card sits on the left or right edge of the work area is shortened when its bottom would pass that area. The bottom of the window then meets the bottom of the work area. A memo that is not on a side edge keeps its height, and the window is not shrunk below its minimum height.

## 3. Pinned tab bar on more than one display

The pinned tab bar is a small pill in the middle of one edge of a display’s work area. The default is unchanged: when pinned mode turns on, the strip sits on the top edge of the display that contains the visible composer, otherwise the display under the cursor, otherwise the primary display.

Settings, under Window & behavior, choose the display and the edge. The display is follow the cursor, one connected display, or every display. The edge is top, bottom, left, or right. Every display opens one strip window on each display. Closed, it shows one color chip per tab; on hover it opens and shows the names. Left and right are a column of chips that widens to a list, with the tab menu opening inward. The choice is saved and applied immediately when pinned mode is already on. A chosen display is remembered by its name. If it is unplugged, the strip follows the cursor until that display is back.

The window is only as large as the pill, so the rest of the edge stays free for other apps. The page measures the tabs and asks for a size with `set_pin_strip_size`; Rust centers that size on the edge and stops at its ends, where the tabs scroll. The window grows before an opening transition and shrinks after a closing one.

The bar stays in front of the memos. It opens when a dragged memo’s card comes within 32 px of it, or the pointer within 120 px (`memo_nears_strip`), so the tabs are there to aim at.

Dragging a tab changes the order. Right-click (or double-click) opens the tab’s name, color, and Delete. The memos of a deleted tab stay pinned and move to the tab before it, or to the next one if it was the first. The last tab cannot be deleted.

## 4. Normal editor

The normal editor is the line editor in wysiwyg-markdown.md. The caret stays in the row it is editing. Backspace in an empty code block removes that block.
