# How every window looks and behaves

One way to do each thing. A change that needs another way changes this page
first, and then every place.

## Asking for a file or folder

- One row: the name of the field, the field, **Choose...**, then the button that
  acts on it. The path can still be typed or pasted.
- Code: `Chooser::field` in `crates/app/src/file_picker.rs`; nothing else draws
  a path field. `crates/app/tests/ui_standard.rs` fails when one does.
- The chooser is the same everywhere: **Up**, **Home folder**, **Refresh**, the
  folder shown, **Show hidden files**, name, size and date, double-click to
  open or choose, **Cancel** last.

## Input fields

- A field has a visible name in front of it, tied to it for screen readers.
- Grey text inside a field is only an example of what to type, never the name:
  it is gone as soon as one types. (Older fields are still being brought in
  line.)

## Questions

- A question that removes or overwrites names what it is about. Removing
  something kept goes through `Removal` (`crates/app/src/confirm.rs`): **Delete**,
  then **Cancel** or **Really delete**.
- **Cancel** comes first and Enter does not agree.
