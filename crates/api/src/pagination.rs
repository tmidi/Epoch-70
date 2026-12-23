//! `?limit=` and `?cursor=`, and the body of every list.

use axum::extract::{FromRequestParts, Query};
use axum::http::request::Parts;
use patchfleet_db::{Page, Paged};
use patchfleet_protocol::encoding::{b64url_decode, b64url_encode};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::ApiError;

const DEFAULT_LIMIT: u32 = 50;
const MAX_LIMIT: u32 = 200;

/// The page that the query string asks for.
pub(crate) struct Pagination(pub Page);

#[derive(Deserialize)]
struct Parameters {
    limit: Option<u32>,
    cursor: Option<String>,
}

impl<S: Sync> FromRequestParts<S> for Pagination {
    type Rejection = ApiError;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Self::Rejection> {
        let refused = ApiError::InvalidRequest;
        // The rejection is dropped: it quotes the query string.
        let Query(parameters) = Query::<Parameters>::try_from_uri(&parts.uri)
            .map_err(|_| refused("The query string is not valid."))?;
        let limit = parameters.limit.unwrap_or(DEFAULT_LIMIT);
        if !(1..=MAX_LIMIT).contains(&limit) {
            return Err(refused("The limit must be from 1 to 200."));
        }
        let after = parameters
            .cursor
            .map(|cursor| parse_cursor(&cursor).ok_or(refused("The cursor is not valid.")))
            .transpose()?;
        Ok(Pagination(Page { limit, after }))
    }
}

/// Opaque to clients: the ID of the last item in base64url.
fn cursor(id: Uuid) -> String {
    b64url_encode(id.as_bytes())
}

fn parse_cursor(text: &str) -> Option<Uuid> {
    Uuid::from_slice(&b64url_decode(text).ok()?).ok()
}

/// The body of a list.
#[derive(Serialize)]
pub(crate) struct List<T> {
    items: Vec<T>,
    next_cursor: Option<String>,
}

impl<T> List<T> {
    pub(crate) fn new<Row>(page: Paged<Row>, item: impl Fn(Row) -> T) -> Self {
        List {
            items: page.items.into_iter().map(item).collect(),
            next_cursor: page.next.map(cursor),
        }
    }
}
