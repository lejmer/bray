use bray_compilation::CancellationToken;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::model::{
    DocumentParams, ReferenceParams, SemanticTokenDeltaParams, SemanticTokenRangeParams, TextDocumentPositionParams,
};
use crate::query::Query;
use crate::workspace::{DocumentSnapshot, Workspace, WorkspaceError};

pub(super) struct PendingTask {
    pub(super) id: Option<Value>,
    pub(super) diagnostic_id: Option<u64>,
    pub(super) document: DocumentSnapshot,
    pub(super) query: Query,
    pub(super) cancellation: CancellationToken,
}

pub(super) fn prepare_request(
    workspace: &Workspace,
    id: Value,
    method: &str,
    params: Value,
    multiline_semantic_tokens: bool,
) -> Result<PendingTask, RequestPreparationError> {
    let (uri, query) = match method {
        "textDocument/hover" => {
            let params = parameters::<TextDocumentPositionParams>(params)?;

            (params.text_document.uri, Query::Hover(params.position))
        }
        "textDocument/definition" => {
            let params = parameters::<TextDocumentPositionParams>(params)?;

            (params.text_document.uri, Query::Definition(params.position))
        }
        "textDocument/references" => {
            let params = parameters::<ReferenceParams>(params)?;

            (
                params.position.text_document.uri,
                Query::References {
                    position: params.position.position,
                    include_declaration: params.context.include_declaration,
                },
            )
        }
        "textDocument/completion" => {
            let params = parameters::<TextDocumentPositionParams>(params)?;

            (params.text_document.uri, Query::Completion(params.position))
        }
        "completionItem/resolve" => {
            let item = parameters::<crate::model::CompletionItem>(params)?;

            (item.data.uri.clone(), Query::CompletionResolve(Box::new(item)))
        }
        "textDocument/codeAction" => {
            let params = parameters::<crate::model::CodeActionParams>(params)?;

            (
                params.text_document.uri,
                Query::CodeActions { range: params.range, context: params.context },
            )
        }
        "textDocument/signatureHelp" => {
            let params = parameters::<TextDocumentPositionParams>(params)?;

            (params.text_document.uri, Query::SignatureHelp(params.position))
        }
        "textDocument/documentSymbol" => {
            let params = parameters::<DocumentParams>(params)?;

            (params.text_document.uri, Query::DocumentSymbols)
        }
        "textDocument/semanticTokens/full" => {
            let params = parameters::<DocumentParams>(params)?;

            (
                params.text_document.uri,
                Query::SemanticTokens { multiline_support: multiline_semantic_tokens },
            )
        }
        "textDocument/semanticTokens/full/delta" => {
            let params = parameters::<SemanticTokenDeltaParams>(params)?;

            (
                params.text_document.uri,
                Query::SemanticTokenChanges {
                    previous: params.previous_result_id,
                    multiline_support: multiline_semantic_tokens,
                },
            )
        }
        "textDocument/semanticTokens/range" => {
            let params = parameters::<SemanticTokenRangeParams>(params)?;

            (
                params.text_document.uri,
                Query::SemanticTokensInRange {
                    range: params.range,
                    multiline_support: multiline_semantic_tokens,
                },
            )
        }
        "textDocument/diagnostic" => {
            let params = parameters::<DocumentParams>(params)?;

            (params.text_document.uri, Query::Diagnostics)
        }
        _ => return Err(RequestPreparationError::MethodNotFound),
    };

    let document = workspace
        .document(&uri)
        .ok_or(RequestPreparationError::Workspace(WorkspaceError::DocumentNotFound))?;

    Ok(PendingTask {
        id: Some(id),
        diagnostic_id: None,
        document,
        query,
        cancellation: CancellationToken::new(),
    })
}

pub(super) fn diagnostic_task(document: DocumentSnapshot, id: u64) -> PendingTask {
    PendingTask {
        id: None,
        diagnostic_id: Some(id),
        document,
        query: Query::Diagnostics,
        cancellation: CancellationToken::new(),
    }
}

pub(super) fn request_key(id: &Value) -> String {
    id.to_string()
}

fn parameters<T: DeserializeOwned>(params: Value) -> Result<T, RequestPreparationError> {
    serde_json::from_value(params).map_err(RequestPreparationError::InvalidParams)
}

pub(super) enum RequestPreparationError {
    InvalidParams(serde_json::Error),
    MethodNotFound,
    Workspace(WorkspaceError),
}
