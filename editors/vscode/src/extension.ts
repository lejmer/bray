import * as fs from "fs";
import * as path from "path";
import * as vscode from "vscode";
import { LanguageClient, LanguageClientOptions, ServerOptions } from "vscode-languageclient/node";

let client: LanguageClient | undefined;

/** Starts `bray lsp` for the first workspace folder, and starts it again when a Bray setting changes. */
export async function activate(context: vscode.ExtensionContext): Promise<void> {
    const folder = vscode.workspace.workspaceFolders?.[0];

    if (folder === undefined) {
        return;
    }

    context.subscriptions.push(
        vscode.workspace.onDidChangeConfiguration(async (event) => {
            if (event.affectsConfiguration("bray", folder)) {
                await client?.stop();
                await start(context, folder);
            }
        }),
    );

    await start(context, folder);
}

export async function deactivate(): Promise<void> {
    await client?.stop();
}

async function start(context: vscode.ExtensionContext, folder: vscode.WorkspaceFolder): Promise<void> {
    const configuration = vscode.workspace.getConfiguration("bray", folder);
    const args = ["lsp", "--workspace", folder.uri.fsPath];
    const target = configuration.get<string>("target", "");

    if (target !== "") {
        args.push("--target", target);
    }

    if (configuration.get<boolean>("standardLibrarySource", false)) {
        args.push("--standard-library-source");
    }

    const serverOptions: ServerOptions = {
        command: brayExecutable(configuration, context),
        args,
        options: { cwd: folder.uri.fsPath },
    };

    const clientOptions: LanguageClientOptions = {
        documentSelector: [{ scheme: "file", language: "bray" }],
        workspaceFolder: folder,
    };

    client = new LanguageClient("bray", "Bray", serverOptions, clientOptions);

    await client.start();
}

/**
 * Returns the `bray` executable to start: the `bray.path` setting when it is set, else the one that
 * `cargo xtask editor vscode install` built and recorded in the package, else `bray` on `PATH`.
 */
function brayExecutable(configuration: vscode.WorkspaceConfiguration, context: vscode.ExtensionContext): string {
    const configured = configuration.get<string>("path", "");

    if (configured !== "") {
        return configured;
    }

    const recorded = path.join(context.extensionPath, "out", "bray-executable");

    return fs.existsSync(recorded) ? fs.readFileSync(recorded, "utf8") : "bray";
}
