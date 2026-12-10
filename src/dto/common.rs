use serde::Serialize;
use utoipa::ToSchema;

#[derive(Debug, Serialize, ToSchema)]
pub struct EmptyData {}

#[derive(Debug, Serialize, ToSchema)]
pub struct PaginationMeta {
    pub page: u32,
    pub page_size: u32,
    pub total_items: i64,
    pub total_pages: i64,
    pub from: Option<i64>,
    pub to: Option<i64>,
}

impl PaginationMeta {
    /// Derives the pagination metadata for one page of results.
    ///
    /// Computes total pages with ceiling division and the inclusive
    /// `from`/`to` item offsets ("Showing X–Y of Z"); both offsets are `None`
    /// when there are no rows.
    pub fn new(page: u32, page_size: u32, total_items: i64) -> Self {
        let total_pages = if total_items == 0 {
            0
        } else {
            (total_items + i64::from(page_size) - 1) / i64::from(page_size)
        };
        let from = if total_items == 0 {
            None
        } else {
            Some(i64::from(page - 1) * i64::from(page_size) + 1)
        };
        let to = from.map(|from| (from + i64::from(page_size) - 1).min(total_items));
        Self {
            page,
            page_size,
            total_items,
            total_pages,
            from,
            to,
        }
    }
}
