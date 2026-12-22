use bray_compilation::CancellationToken;
use serde::de::DeserializeOwned;
use serde_json::Value;

use crate::model::{
    DocumentParams, ReferenceParams, SemanticTokenDeltaParams, SemanticTokenRangeParams, TextDocumentPositionParams,
};
use crate::query::Query;
use crate::workspace::DocumentSnapshot;

/// A query for a worker.
pub(super) struct PendingTask {
    /// Distinguishes the task from every other one.
    pub(super) task: u64,
    /// The request that the result answers. Diagnostics that the server publishes on its own have none.
    pub(super) id: Option<Value>,
    pub(super) document: DocumentSnapshot,
    pub(super) query: Query,
    pub(super) cancellation: CancellationToken,
}

impl PendingTask {
    pub(super) fn new(task: u64, id: Option<Value>, document: DocumentSnapshot, query: Query) -> Self {
        Self {
            task,
            id,
            document,
            query,
            cancellation: CancellationToken::new(),
        }
    }
}

/// Reads a request for a document. Returns the document's URI and the query that answers the request.
pub(super) fn parse_request(
    method: &str,
    params: Value,
    multiline_semantic_tokens: bool,
) -> Result<(String, Query), RequestError> {
    let request = match method {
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
        _ => return Err(RequestError::MethodNotFound),
    };

    Ok(request)
}

fn parameters<T: DeserializeOwned>(params: Value) -> Result<T, RequestError> {
    serde_json::from_value(params).map_err(RequestError::InvalidParams)
}

pub(super) enum RequestError {
    InvalidParams(serde_json::Error),
    MethodNotFound,
}
