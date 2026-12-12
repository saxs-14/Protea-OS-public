# Translations

`protea-desktop` is translated with gettext `.po` files, compiled into
the binary (see `src/bin/protea-desktop/i18n.rs`). Any PO editor
(Poedit, Lokalize, Weblate) can open them.

| File | Language | Status |
|---|---|---|
| `zu.po` | isiZulu | **Draft**: machine-assisted, not yet reviewed |
| `ve.po` | Tshivenḓa | **Draft**: machine-assisted, not yet reviewed |

Every entry is marked `#, fuzzy` until a fluent speaker has checked it.
Reviewers: correct the `msgstr`, remove the `#, fuzzy` line, and keep
any `{}` placeholder (the program puts a number there). Strings with no
translation show in English.

To add a string: wrap it in `tr("...")` (or `trf` with `{}` placeholders)
in the code, then add the same `msgid` to each `.po` file. The unit test
`every_catalogue_parses_and_keeps_placeholders` checks the files.

Covered so far: the sign-in screen, the taskbar's Start, Restart, Shut
down and Settings, and the language setting. The rest of the shell is
still English only.
