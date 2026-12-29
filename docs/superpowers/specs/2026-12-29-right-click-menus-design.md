# Right-click menus: short design

Status: approved on 2026-12-29.

## Why

Right-clicking does nothing in Blitz today. People expect it to offer what they can do with the thing
under the pointer. Figma has no design for this, so these menus use the look of the main menu there.

## What you see

Right-click opens a menu at the pointer. What is in it depends on what you clicked.

| Tab | Bookmark or shortcut | Text field | Page | New tab page, empty area |
|---|---|---|---|---|
| Reload | Open | Cut | Back | Edit new tab page |
| Duplicate | Open in new tab | Copy | Forward | Pause motion |
| Share with Bolt | Copy address | Paste | Reload | *line* |
| *line* | *line* | Paste and go | *line* | Bookmarks bar (switch) |
| Close tab | Remove bookmark | *line* | Bookmark this page | |
| Close other tabs | | Select all | Copy address | |
| Close tabs to the right | | | Share with Bolt | |

- Labels follow the state: Stop sharing with Bolt, Remove bookmark, Play motion.
- **Remove bookmark** is only there for bookmarks. The new tab page's shortcuts are fixed.
- **Paste and go** is only there in the address bar and the search field.
- **API key field:** Paste and Select all only, because the key can't be copied out.
- **Share with Bolt** is only there while a model is connected and the tab is a web page. It ticks the
  tab in Bolt's panel and opens the panel. Nothing is sent until you send a message.
- Rows that can't be used right now are gray, such as Cut with nothing selected. They stay in place
  so the menu doesn't change shape.

## How it behaves

- Opens when the right button is released. Right-clicking a tab does not switch to it.
- Grows from the pointer. Near an edge it opens the other way, so it is never cut off.
- Click outside, Esc, scrolling, or resizing closes it. Another right-click moves it.
- A right-click in a text field keeps the selection if you click inside it. Otherwise it moves the
  caret there first.
- **Keyboard:** Shift+F10 or the Menu key opens the menu of the focused control. Arrow keys skip gray
  rows. Closing it returns focus to where it was.
- **Mac:** Ctrl+click also opens it.
- **Screen readers** can open it too, and hear it as a menu with its items.

## Look

The main menu's own style: 44 px rows, 12 px row corners, 20 px menu corners, the same colors and
opening motion. It is 260 px wide instead of 300. The longest menu is 350 px tall, which fits the
smallest window. No icons, like the main menu.

## Approaches

- **A. Blitz's own menus (recommended).** One new kind of the menus Blitz already draws. They look
  right, already work with keyboard and screen readers, and need no library. What is new: opening at a
  point, and gray rows.
- **B. The system's menus.** They feel native, but look unlike the rest of Blitz, differ on each
  system, and need a library.
- **C. A new compact menu** with 32 px rows. Fits more, but is a second menu style to maintain, and
  smaller to hit.

## Not in this version

- Links, images and selected text on web pages. They need the web engine, which doesn't show pages
  yet. The Page menu covers the page as a whole until then.
- Rows inside open menus, such as History and bookmark folders. Middle-click already opens those in a
  new tab.
- Pin, mute, and reopen closed tab. Blitz has nothing on screen for them yet. Closed tabs can be
  found in History.
- Renaming, moving or editing bookmarks.

## How we'll know it works

- Each menu shows the right rows in each state, and every row does what it says.
- Close other tabs and Close tabs to the right close exactly those tabs.
- The API key can't be copied through the menu.
- Menus stay inside the window in every corner, at the smallest size.
- Opened and used by mouse, by keyboard alone, and through a screen reader, in the running app.
- Blitz still uses no CPU while a menu is open and nothing moves.
