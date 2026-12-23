# VS Code extension

The Bray extension for Visual Studio Code lives in `editors/vscode`. It starts `bray lsp` for the open workspace, so
VS Code shows the same diagnostics as `bray check`, together with hover, go to definition, references, completion,
signature help, document symbols and semantic highlighting. It also sets up comments, brackets and indentation for
`.bray` files, and highlights keywords, numbers, characters, strings and comments before the language server answers.

The extension is not published to a marketplace. Install it from a checkout of the repository.

## Install from the checkout

You need [LLVM](../contributing/llvm.md) provisioned with `cargo llvm fetch`, Node.js with npm, and the `code` command
of VS Code on `PATH`. Then run this command from the root of the checkout:

```text
cargo xtask editor vscode install
```

The command builds `bray`, `brayc` and `bray-lsp` in `target/tooling`, builds the standard library for the host
target beside them, then packages the extension and installs it into VS Code. The package records the path of the
`bray` it built, and the extension starts that `bray` while the `bray.path` setting is empty. The command does not
change your VS Code settings. Run it again after you pull or change the compiler to update the tools and the extension.

Then open a folder that contains `bray-workspace.json`, such as `examples/hello_world`.

## Build and package only

These commands work without the compiler tools:

| Command                             | Effect                                                           |
|-------------------------------------|------------------------------------------------------------------|
| `cargo xtask editor vscode build`   | Installs the locked npm dependencies and compiles the extension. |
| `cargo xtask editor vscode package` | Builds the extension and writes `target/editors/bray.vsix`.      |

Pass `--output <file.vsix>` to `package` to write the package somewhere else. A package from `package` names no `bray`
executable, so the extension uses the `bray.path` setting or finds `bray` on `PATH`. To install a package without the
`code` command, open the Extensions view in VS Code, choose **Install from VSIX...** from its menu, and select the file.

## Use

The extension starts the language server when VS Code opens a folder that contains `bray-workspace.json`. It serves the
first folder of a multi-root workspace.

| Setting                      | Default | Meaning                                                                      |
|------------------------------|---------|------------------------------------------------------------------------------|
| `bray.path`                  | empty   | The `bray` executable. A bare name is looked up on `PATH`.                   |
| `bray.target`                | empty   | The workspace target to analyze. Empty selects the workspace's first target. |
| `bray.standardLibrarySource` | `false` | Serve the folder as the standard library source workspace.                   |

When `bray.path` is empty, the extension starts the `bray` that `cargo xtask editor vscode install` built, or `bray`
on `PATH` if the package names none. Turn on `bray.standardLibrarySource` only in the `standard-library` folder of the
repository. The server restarts when a Bray setting changes.

Diagnostics use the display language of VS Code when the toolchain has [translations](bray.md#message-language) for it.
Otherwise they are in English.

## Syntax highlighting

`editors/vscode/syntaxes/bray.tmLanguage.json` is generated from the
[lexical grammar](../language/lexical-grammar.ebnf). Do not edit it by hand. `cargo xtask style` regenerates it, so run
that after a change to the lexical grammar. `cargo xtask style check` and `cargo test -p xtask` fail when the generated
file is out of date. Generating the grammar does not need Node.
