# VS Code extension

The Bray extension for Visual Studio Code lives in `editors/vscode`. It starts `bray lsp` for the open workspace, so
VS Code shows the same diagnostics as `bray check`, together with hover, go to definition, references, completion,
signature help, document symbols and semantic highlighting. It also sets up comments, brackets and indentation for
`.bray` files, and highlights keywords, numbers, characters, strings and comments before the language server answers.

The extension is not published to a marketplace. Build it from the repository and install the package file.

## Requirements

- An installed Bray toolchain, with `bray` on `PATH` or set in the `bray.path` setting.
- Node.js with npm, only to build the extension. Nothing else in the repository needs Node.

## Build and install

Run these commands from the root of the checkout:

```text
cargo xtask editor package
code --install-extension target/editors/bray.vsix
```

`cargo xtask editor package` installs the locked npm dependencies, compiles the extension and writes the package to
`target/editors/bray.vsix`. Pass `--output <file.vsix>` to write it somewhere else. `cargo xtask editor build` only
installs the dependencies and compiles the extension, which is enough to check a change.

To install the package without the `code` command, open the Extensions view in VS Code, choose **Install from VSIX...**
from its menu, and select the file.

## Use

Open a folder that contains `bray-workspace.json`. The extension starts the language server for that folder when VS Code
opens it. It serves the first folder of a multi-root workspace.

| Setting                      | Default | Meaning                                                                      |
|------------------------------|---------|------------------------------------------------------------------------------|
| `bray.path`                  | `bray`  | The `bray` executable. A bare name is looked up on `PATH`.                   |
| `bray.target`                | empty   | The workspace target to analyze. Empty selects the workspace's first target. |
| `bray.standardLibrarySource` | `false` | Serve the folder as the standard library source workspace.                   |

Turn on `bray.standardLibrarySource` only in the `standard-library` folder of the repository. The server restarts
when a Bray setting changes.

## Syntax highlighting

`editors/vscode/syntaxes/bray.tmLanguage.json` is generated from the
[lexical grammar](../language/lexical-grammar.ebnf). Do not edit it by hand. Run `cargo xtask editor grammar` after a
change to the lexical grammar, or run `cargo xtask style`, which regenerates it too. `cargo xtask style check` and
`cargo test -p xtask` fail when the generated file is out of date. Generating the grammar does not need Node.
