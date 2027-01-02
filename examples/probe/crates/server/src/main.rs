#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    probe_server::run(&probe_server::Random).await
}
