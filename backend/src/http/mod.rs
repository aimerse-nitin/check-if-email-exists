mod error;
mod v0;
mod v1;
mod version;

use crate::config::BackendConfig;
use check_if_email_exists::LOG_TARGET;
use error::handle_rejection;
pub use error::ReacherResponseError;
use sqlxmq::JobRunnerHandle;
use std::env;
use std::net::IpAddr;
use std::sync::Arc;
use tracing::info;
pub use v0::check_email::post::CheckEmailRequest;
use warp::http::StatusCode;
use warp::Filter;

pub fn create_routes(
	config: Arc<BackendConfig>,
) -> impl Filter<Extract = (impl warp::Reply,), Error = warp::Rejection> + Clone {
	let pg_pool = config.get_pg_pool();

	version::get::get_version(Arc::clone(&config))
		.or(v0::check_email::post::post_check_email(Arc::clone(&config)))
		// The 3 following routes will 404 if o is None.
		.or(v0::bulk::post::create_bulk_job(
			Arc::clone(&config),
			pg_pool.clone(),
		))
		.or(v0::bulk::get::get_bulk_job_status(
			Arc::clone(&config),
			pg_pool.clone(),
		))
		.or(v0::bulk::results::get_bulk_job_result(
			Arc::clone(&config),
			pg_pool,
		))
		.or(v1::check_email::post::v1_check_email(Arc::clone(&config)))
		.or(v1::bulk::post::v1_create_bulk_job(Arc::clone(&config)))
		.or(v1::bulk::get_progress::v1_get_bulk_job_progress(
			Arc::clone(&config),
		))
		.or(v1::bulk::get_results::v1_get_bulk_job_results(config))
		.recover(handle_rejection)
}

/// Runs the Warp server.
///
/// This function starts the Warp server and listens for incoming requests.
/// It returns a `Result` indicating whether the server started successfully or
/// encountered an error, as well as an optional `JobRunnerHandle` if the bulk
/// job listener is enabled. The handle can be used to stop the listener or to
/// keep it alive.
pub async fn run_warp_server(
	config: Arc<BackendConfig>,
) -> Result<Option<JobRunnerHandle>, anyhow::Error> {
	let allow_unauthenticated = env::var("RCH_ALLOW_UNAUTHENTICATED")
		.map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
		.unwrap_or(false);
	let has_secret = config
		.header_secret
		.as_ref()
		.map(|s| !s.trim().is_empty())
		.unwrap_or(false);
	if !has_secret && !allow_unauthenticated {
		anyhow::bail!(
			"Refusing to start HTTP server without RCH__HEADER_SECRET (set RCH_ALLOW_UNAUTHENTICATED=1 to bypass for local dev only)."
		);
	}

	let host = config
		.http_host
		.parse::<IpAddr>()
		.unwrap_or_else(|_| panic!("Invalid host: {}", config.http_host));
	// For backwards compatibility, we allow the port to be set via the
	// environment variable PORT, instead of the new configuration file. The
	// PORT environment variable takes precedence.
	let port = env::var("PORT")
		.map(|port: String| {
			port.parse::<u16>()
				.unwrap_or_else(|_| panic!("Invalid port: {}", port))
		})
		.unwrap_or(config.http_port);

	let routes = create_routes(Arc::clone(&config));

	// Run v0 bulk job listener.
	let is_bulk_enabled = env::var("RCH_ENABLE_BULK").unwrap_or_else(|_| "0".into()) == "1";
	let runner = if is_bulk_enabled {
		let pg_pool = config.get_pg_pool().expect(
			"Please set the RCH__STORAGE__POSTGRES__DB_URL environment when RCH_ENABLE_BULK is set",
		);
		let runner = v0::bulk::create_job_registry(&pg_pool).await?;
		Some(runner)
	} else {
		None
	};

	info!(target: LOG_TARGET, host=?host,port=?port, "Server is listening");
	warp::serve(routes).run((host, port)).await;

	// Returning runner, because dropping it would stop the listener.
	Ok(runner)
}

/// The header which holds the Reacher backend secret.
pub const REACHER_SECRET_HEADER: &str = "x-reacher-secret";

fn constant_time_eq(expected: &[u8], provided: &[u8]) -> bool {
	if expected.len() != provided.len() {
		return false;
	}
	let mut diff = 0u8;
	for (&a, &b) in expected.iter().zip(provided.iter()) {
		diff |= a ^ b;
	}
	diff == 0
}

/// Warp filter to check that the header secret matches in constant time.
pub fn check_header(config: Arc<BackendConfig>) -> warp::filters::BoxedFilter<()> {
	let expected = config
		.header_secret
		.as_ref()
		.map(|s| s.trim().to_string())
		.filter(|s| !s.is_empty());

	match expected {
		Some(secret) => warp::header::optional::<String>(REACHER_SECRET_HEADER)
			.and_then(move |provided: Option<String>| {
				let expected_secret = secret.clone();
				async move {
					let matched = provided
						.as_deref()
						.map(str::trim)
						.map(|p| constant_time_eq(expected_secret.as_bytes(), p.as_bytes()))
						.unwrap_or(false);
					if matched {
						Ok::<(), warp::Rejection>(())
					} else {
						Err(warp::reject::custom(ReacherResponseError::new(
							StatusCode::UNAUTHORIZED,
							"Unauthorized",
						)))
					}
				}
			})
			.untuple_one()
			.boxed(),
		None => {
			let allow_unauth = env::var("RCH_ALLOW_UNAUTHENTICATED")
				.map(|v| v == "1" || v.eq_ignore_ascii_case("true"))
				.unwrap_or(false);
			if allow_unauth || cfg!(test) {
				warp::any().boxed()
			} else {
				warp::any()
					.and_then(|| async {
						Err::<(), warp::Rejection>(warp::reject::custom(
							ReacherResponseError::new(
								StatusCode::INTERNAL_SERVER_ERROR,
								"Server authentication misconfigured",
							),
						))
					})
					.untuple_one()
					.boxed()
			}
		}
	}
}

#[cfg(test)]
mod tests {
	use super::*;
	use warp::test::request;

	#[tokio::test]
	async fn check_header_protects_version_and_bulk_routes() {
		let mut cfg = BackendConfig::empty();
		cfg.header_secret = Some("top-secret-token".into());
		let routes = create_routes(Arc::new(cfg));

		for path in ["/version", "/v0/bulk/1", "/v0/bulk/1/results", "/v1/bulk/1", "/v1/bulk/1/results"] {
			let resp = request().method("GET").path(path).reply(&routes).await;
			assert_eq!(resp.status(), StatusCode::UNAUTHORIZED, "expected 401 on {path}");
		}

		let bad = request()
			.method("GET")
			.path("/version")
			.header("x-reacher-secret", "wrong-secret")
			.reply(&routes)
			.await;
		assert_eq!(bad.status(), StatusCode::UNAUTHORIZED);

		let ok = request()
			.method("GET")
			.path("/version")
			.header("x-reacher-secret", "top-secret-token")
			.reply(&routes)
			.await;
		assert_eq!(ok.status(), StatusCode::OK);
	}
}
