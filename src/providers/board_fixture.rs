//! Synthetic fixture for the existing CRM list, field PATCH and company read operations.
//! No ranks, board revisions, version preconditions, receipts or new backend primitives.
use super::crm_app_fixture;
use serde_json::{Value, json};

pub const STAGES: [&str; 6] = [
    "new",
    "screening",
    "meeting",
    "proposal",
    "customer",
    "lost",
];
pub struct Store {
    inner: crm_app_fixture::Store,
}
impl Default for Store {
    fn default() -> Self {
        let mut inner = crm_app_fixture::Store::default();
        // Seed other columns through the same ordinary create operation.
        for (stage_index, stage) in STAGES.iter().enumerate().skip(1) {
            for i in 1..=3 {
                let _ = inner.call(
                    "/demo-api/p7_create_opportunity",
                    json!({
                        "name": format!("{} opportunity {stage_index}-{i}", ["Aster", "Beacon", "Cedar"][i - 1]),
                        "stage": stage, "amount": "1000.00", "close_date": null,
                        "company_id": "00000000-0000-4000-8000-000000000101",
                        "point_of_contact_id": null, "owner_id": null
                    }),
                );
            }
        }
        Self { inner }
    }
}
impl Store {
    pub fn query_readonly(&self, path: &str, input: Value) -> Result<Value, u16> {
        let operation = match path {
            "/demo-api/p8_page" => "list_opportunities",
            "/demo-api/p8_label" => "get_company",
            "/demo-api/p8_get" => "get_opportunity",
            "/demo-api/p8_move" | "/demo-api/p8_edit" | "/demo-api/p8_delete" => return Err(405),
            _ => return Err(404),
        };
        self.inner
            .query_readonly(&format!("/demo-api/p7_{operation}"), input)
    }
    pub fn call(&mut self, path: &str, input: Value) -> Result<Value, u16> {
        let operation = match path {
            "/demo-api/p8_page" => "list_opportunities",
            "/demo-api/p8_move" => "update_opportunity",
            "/demo-api/p8_label" => "get_company",
            // Test access to ordinary writers; these are not board actor grants.
            "/demo-api/p8_get" => "get_opportunity",
            "/demo-api/p8_edit" => "update_opportunity",
            "/demo-api/p8_delete" => "delete_opportunity",
            _ => return Err(404),
        };
        self.inner.call(&format!("/demo-api/p7_{operation}"), input)
    }
}
