use axum::{Router, routing::{get,post}, Json, http::{HeaderMap,StatusCode,Method,HeaderValue,header}};
use serde::Deserialize;
use serde_json::{json,Value};
use tower_http::cors::CorsLayer;
#[derive(Deserialize)]
struct Input { tasks: [bool;7] }
async fn health()->Json<Value>{Json(json!({"status":"ok","backend":"rust-axum"}))}
async fn score(headers:HeaderMap,Json(input):Json<Input>)->Result<Json<Value>,StatusCode>{
 let token=headers.get(header::AUTHORIZATION).and_then(|v|v.to_str().ok()).and_then(|v|v.strip_prefix("Bearer ")).ok_or(StatusCode::UNAUTHORIZED)?;
 let key=std::env::var("FIREBASE_API_KEY").map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
 let response=reqwest::Client::new().post("https://identitytoolkit.googleapis.com/v1/accounts:lookup").query(&[("key",key)]).json(&json!({"idToken":token})).send().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 if !response.status().is_success(){return Err(StatusCode::UNAUTHORIZED)}
 let data:Value=response.json().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 if data["users"].as_array().and_then(|a|a.first()).and_then(|u|u["localId"].as_str()).is_none(){return Err(StatusCode::UNAUTHORIZED)}
 let completed=input.tasks.iter().filter(|&&v|v).count();
 Ok(Json(json!({"completed":completed,"total":7,"percentage":completed as f64/7.0*100.0})))
}
#[tokio::main]
async fn main(){
 let cors=CorsLayer::new().allow_origin(HeaderValue::from_static("https://logesh-progress.github.io")).allow_methods([Method::GET,Method::POST]).allow_headers([header::AUTHORIZATION,header::CONTENT_TYPE]);
 let app=Router::new().route("/health",get(health)).route("/api/score",post(score)).layer(cors);
 let port=std::env::var("PORT").unwrap_or_else(|_|"10000".into());
 let listener=tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await.unwrap();
 axum::serve(listener,app).await.unwrap();
}
