# windows-reactor 0.101.0, changed for Episodist

The crate as published (MIT or Apache-2.0, see its licenses), with two changes: a dialog can be
made wider than WinUI's default (`ContentDialogMaxWidth`, 548 px).

- `ContentDialog::max_width(f64)` (generated_declarations.rs)
- applied as the dialog's own `ContentDialogMaxWidth` resource: `set_content_dialog_max_width`
  (native/winui/content_dialog.rs), called from `apply_property` (native/winui/objects.rs)

And a button's menu (`.menu(…)` on a Button, DropDownButton or SplitButton) drops down under it
(WinUI opened it above), and a split button's menu is its arrow's: `set_menu`
(native/winui/attachments.rs).

Every change is marked `EPISODIST`. When moving to a newer windows-reactor, carry them over (or
drop them, should it offer this itself).
