# Languages

Type `:language` followed by a space to see the languages in your build. Try `:language ru` for Russian or `:language system` to follow your device. The interface changes immediately.

## Adding a language

Start with a copy of the [source code](https://github.com/archhaze24/honeyamp) and the build tools for [macOS](getting-started.md#building-on-macos), [Linux](getting-started.md#building-on-linux) or [Windows](getting-started.md#building-on-windows). The player uses Fluent, a text format for translations.

Copy [en.ftl](../assets/locales/en.ftl) to a new `.ftl` file in the same folder. Replace the first four lines. For example, a language available only by manual selection could use

```ftl
# code: sailor
# name: Sailor
# locales:
# plural: en
```

- `code` is the unique name used by `:language` and the config file. Use ASCII letters, digits and hyphens. The code `system` is reserved.
- `name` is the language name as readers of that language would write it.
- `locales` lists system language tags separated by spaces. For example, `fr-CA fr` matches Canadian French and other French variants. A more specific tag wins. Leave the line empty for manual selection only.
- `plural` is a language tag such as `en` or `fr-CA` that sets the plural rules. A fictional language can borrow an existing language’s rules.

Translate the text after each equals sign. Keep message identifiers, variables such as `{ $count }`, command names and shortcuts intact. Use the [plural categories for your language](https://www.unicode.org/cldr/charts/latest/supplemental/language_plural_rules.html) in messages that depend on a number. For example, English uses `[one]` and `*[other]`. The star marks the default. Where both appear, `$count` chooses the branch and `$text` displays the formatted number.

Quit the installed player. In the repository root, run `cargo test -p honeyamp-i18n` and then `cargo run -p honeyamp`. The build picks up every `.ftl` in the folder. Type `:language` followed by a space and your code to try it.
