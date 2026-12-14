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

async fn identity(headers:&HeaderMap)->Result<(String,String),StatusCode>{
 let token=headers.get(header::AUTHORIZATION).and_then(|v|v.to_str().ok()).and_then(|v|v.strip_prefix("Bearer ")).ok_or(StatusCode::UNAUTHORIZED)?;
 let key=std::env::var("FIREBASE_API_KEY").map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
 let response=reqwest::Client::new().post("https://identitytoolkit.googleapis.com/v1/accounts:lookup").query(&[("key",key)]).json(&json!({"idToken":token})).send().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 if !response.status().is_success(){return Err(StatusCode::UNAUTHORIZED)}
 let data:Value=response.json().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 let uid=data["users"].as_array().and_then(|a|a.first()).and_then(|u|u["localId"].as_str()).ok_or(StatusCode::UNAUTHORIZED)?;
 if uid.contains('/') {return Err(StatusCode::UNAUTHORIZED)}
 Ok((uid.to_owned(),token.to_owned()))
}
async fn firestore(token:&str,path:&str)->Result<Value,StatusCode>{
 let client=reqwest::Client::new();
 let mut docs=Vec::new();let mut page=String::new();
 loop {
 let mut req=client.get(format!("https://firestore.googleapis.com/v1/projects/activity-hq/databases/(default)/documents/{path}")).bearer_auth(token).query(&[("pageSize","300")]);
 if !page.is_empty(){req=req.query(&[("pageToken",&page)]);}
 let response=req.send().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 if !response.status().is_success(){return Err(if response.status().as_u16()==403{StatusCode::FORBIDDEN}else{StatusCode::BAD_GATEWAY})}
 let v:Value=response.json().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 if let Some(a)=v["documents"].as_array(){docs.extend(a.iter().cloned());}
 page=v["nextPageToken"].as_str().unwrap_or("").to_owned();if page.is_empty(){break}
 }
 Ok(json!({"documents":docs}))
}
async fn records(headers:HeaderMap)->Result<Json<Value>,StatusCode>{
 let (uid,token)=identity(&headers).await?;
 Ok(Json(firestore(&token,&format!("users/{uid}/days")).await?))
}
async fn admin(headers:HeaderMap)->Result<Json<Value>,StatusCode>{
 let (uid,token)=identity(&headers).await?;
 if uid!="zrQLT0w3qQTRJ2vDdhv9yrg6STE3"{return Err(StatusCode::FORBIDDEN)}
 Ok(Json(firestore(&token,"sharedReports").await?))
}


#[derive(Deserialize)]
struct RecordInput { day:String,tasks:[bool;7],notes:String }
async fn save_record(headers:HeaderMap,Json(input):Json<RecordInput>)->Result<Json<Value>,StatusCode>{
 let (uid,token)=identity(&headers).await?;
 let b=input.day.as_bytes();
 if b.len()!=10 || b[4]!=b'-' || b[7]!=b'-' || !b.iter().enumerate().all(|(i,c)|i==4||i==7||c.is_ascii_digit()) || input.notes.len()>100000 {return Err(StatusCode::BAD_REQUEST)}
 let month=input.day[5..7].parse::<u32>().unwrap_or(0);
 let day=input.day[8..10].parse::<u32>().unwrap_or(0);
 let year=input.day[..4].parse::<u32>().unwrap_or(0);
 let max=match month{1|3|5|7|8|10|12=>31,4|6|9|11=>30,2=>if year%4==0&&(year%100!=0||year%400==0){29}else{28},_=>0};
 if year==0||day==0||day>max{return Err(StatusCode::BAD_REQUEST)}
 let values:Vec<Value>=input.tasks.iter().map(|v|json!({"booleanValue":v})).collect();
 let response=reqwest::Client::new().patch(format!("https://firestore.googleapis.com/v1/projects/activity-hq/databases/(default)/documents/users/{uid}/days/{}",input.day)).bearer_auth(token).json(&json!({"fields":{"tasks":{"arrayValue":{"values":values}},"notes":{"stringValue":input.notes}}})).send().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 if !response.status().is_success(){return Err(if response.status().as_u16()==403{StatusCode::FORBIDDEN}else{StatusCode::BAD_GATEWAY})}
 let completed=input.tasks.iter().filter(|&&v|v).count();
 Ok(Json(json!({"saved":true,"completed":completed,"total":7,"percentage":completed as f64/7.0*100.0})))
}

#[derive(Deserialize)]
struct AnalyticsInput { day:String, weekly:Vec<String> }
async fn analytics(headers:HeaderMap,Json(input):Json<AnalyticsInput>)->Result<Json<Value>,StatusCode>{
 let (uid,token)=identity(&headers).await?;
 if input.day.len()!=10||!input.day.is_ascii()||input.weekly.len()!=7{return Err(StatusCode::BAD_REQUEST)}
 let raw=firestore(&token,&format!("users/{uid}/days")).await?;
 let mut scores=std::collections::BTreeMap::new();
 if let Some(docs)=raw["documents"].as_array(){for doc in docs{
 if let (Some(name),Some(tasks))=(doc["name"].as_str(),doc["fields"]["tasks"]["arrayValue"]["values"].as_array()){
 if tasks.len()==7&&tasks.iter().all(|v|v["booleanValue"].is_boolean()){
 scores.insert(name.rsplit('/').next().unwrap_or("").to_owned(),tasks.iter().filter(|v|v["booleanValue"]==true).count() as f64/7.0*100.0);
 }
 }
 }}
 let avg=|values:Vec<f64>|if values.is_empty(){None}else{Some(values.iter().sum::<f64>()/values.len() as f64)};
 Ok(Json(json!({"daily":scores.get(&input.day),"weekly":avg(input.weekly.iter().filter_map(|d|scores.get(d).copied()).collect()),"monthly":avg(scores.iter().filter(|(d,_)|d.starts_with(&input.day[..7])).map(|(_,v)|*v).collect()),"daysLogged":scores.len(),"perfectDays":scores.values().filter(|v|**v==100.0).count()})))
}

#[derive(Deserialize)]
struct PrivacyInput { choice:String }
async fn privacy(headers:HeaderMap)->Result<Json<Value>,StatusCode>{
 let (uid,token)=identity(&headers).await?;
 let response=reqwest::Client::new().get(format!("https://firestore.googleapis.com/v1/projects/activity-hq/databases/(default)/documents/users/{uid}/settings/privacy")).bearer_auth(token).send().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 if response.status().as_u16()==404{return Ok(Json(json!({"choice":"pending"})))}
 if !response.status().is_success(){return Err(StatusCode::BAD_GATEWAY)}
 let v:Value=response.json().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 Ok(Json(json!({"choice":v["fields"]["choice"]["stringValue"].as_str().unwrap_or("pending")})))
}
async fn set_privacy(headers:HeaderMap,Json(input):Json<PrivacyInput>)->Result<Json<Value>,StatusCode>{
 let (uid,token)=identity(&headers).await?;
 if !matches!(input.choice.as_str(),"private"|"pending"){return Err(StatusCode::BAD_REQUEST)}
 let root="projects/activity-hq/databases/(default)/documents";
 let writes=json!([{"update":{"name":format!("{root}/users/{uid}/settings/privacy"),"fields":{"choice":{"stringValue":input.choice},"version":{"integerValue":"1"}}}},{"delete":format!("{root}/sharedReports/{uid}")}]);
 let response=reqwest::Client::new().post(format!("https://firestore.googleapis.com/v1/{root}:commit")).bearer_auth(token).json(&json!({"writes":writes})).send().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 if !response.status().is_success(){return Err(StatusCode::BAD_GATEWAY)}
 Ok(Json(json!({"choice":input.choice})))
}

#[tokio::main]
async fn main(){
 let cors=CorsLayer::new().allow_origin(HeaderValue::from_static("https://logesh-progress.github.io")).allow_methods([Method::GET,Method::POST]).allow_headers([header::AUTHORIZATION,header::CONTENT_TYPE]);
 let app=Router::new().route("/health",get(health)).route("/api/score",post(score)).route("/api/records",get(records).post(save_record)).route("/api/admin/reports",get(admin)).route("/api/analytics",post(analytics)).route("/api/privacy",get(privacy).post(set_privacy)).layer(cors);
 let port=std::env::var("PORT").unwrap_or_else(|_|"10000".into());
 let listener=tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await.unwrap();
 axum::serve(listener,app).await.unwrap();
}
