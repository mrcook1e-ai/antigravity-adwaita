//! Standalone stdio mock ACP server binary.
//!
//! Run directly for manual testing or configure as an offline agent profile in `agy-adwaita`:
//! ```bash
//! cargo run -p agy-acp --example mock_acp_server
//! ```

use std::time::Duration;

use agy_acp::mock::{MockServerConfig, run_mock_server};
use tokio::io::BufReader;

#[tokio::main]
async fn main() {
    let reader = BufReader::new(tokio::io::stdin());
    let writer = tokio::io::stdout();
    let config = MockServerConfig {
        chunk_delay: Duration::from_millis(30),
    };
    run_mock_server(reader, writer, config).await;
}
