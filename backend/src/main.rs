use axum::{Router, routing::{get,post}, Json, http::{HeaderMap,StatusCode,Method,HeaderValue,header}};
use serde::Deserialize;
use serde_json::{json,Value};
use tower_http::cors::CorsLayer;
#[derive(Deserialize)]
struct Input { tasks: [bool;7] }
async fn health()->Json<Value>{Json(json!({"status":"ok","backend":"rust-axum","version":3,"revision":"pages-1"}))}
async fn score(headers:HeaderMap,Json(input):Json<Input>)->Result<Json<Value>,StatusCode>{
 identity(&headers).await?;
 let completed=input.tasks.iter().filter(|&&v|v).count();
 Ok(Json(json!({"completed":completed,"total":7,"percentage":completed as f64/7.0*100.0})))
}

use std::{collections::HashMap,sync::{Mutex,OnceLock},time::Instant};

struct Bucket { remaining:f64, last:Instant }
impl Bucket {
 fn take(&mut self,now:Instant,burst:f64,rate:f64)->bool {
  self.remaining=(self.remaining+now.saturating_duration_since(self.last).as_secs_f64()*rate).min(burst);
  self.last=now;
  if self.remaining<1.0{return false}
  self.remaining-=1.0;
  true
 }
}
// Per-process budgets. Never retain bearer tokens or trust client-supplied IP headers.
fn limit(key:&str,burst:f64,rate:f64)->Result<(),StatusCode>{
 static LIMITS:OnceLock<Mutex<HashMap<String,Bucket>>>=OnceLock::new();
 let mut map=LIMITS.get_or_init(Default::default).lock().map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
 let now=Instant::now();
 if map.len()>=1024{
  map.retain(|_,b|now.duration_since(b.last).as_secs()<60);
  if map.len()>=1024&&!map.contains_key(key){return Err(StatusCode::TOO_MANY_REQUESTS)}
 }
 let b=map.entry(key.to_owned()).or_insert(Bucket{remaining:burst,last:now});
 if !b.take(now,burst,rate){return Err(StatusCode::TOO_MANY_REQUESTS)}
 Ok(())
}
async fn protect(request:axum::extract::Request,next:axum::middleware::Next)->axum::response::Response{
 use axum::response::IntoResponse;
 static SLOTS:tokio::sync::Semaphore=tokio::sync::Semaphore::const_new(24);
 let mut response=if request.uri().path()=="/health"{
  next.run(request).await
 }else if let Ok(_permit)=SLOTS.try_acquire(){
  next.run(request).await
 }else{StatusCode::TOO_MANY_REQUESTS.into_response()};
 if response.status()==StatusCode::TOO_MANY_REQUESTS{
  response.headers_mut().insert(header::RETRY_AFTER,HeaderValue::from_static("1"));
 }
 response.headers_mut().insert(header::CACHE_CONTROL,HeaderValue::from_static("no-store"));
 response.headers_mut().insert("x-content-type-options",HeaderValue::from_static("nosniff"));
 response
}
async fn identity(headers:&HeaderMap)->Result<(String,String,String),StatusCode>{
 let token=headers.get(header::AUTHORIZATION).and_then(|v|v.to_str().ok()).and_then(|v|v.strip_prefix("Bearer ")).ok_or(StatusCode::UNAUTHORIZED)?;
 if token.len()>8192||token.split('.').count()!=3||token.bytes().any(|b|!b.is_ascii_alphanumeric()&&!matches!(b,b'-'|b'_'|b'.')){return Err(StatusCode::UNAUTHORIZED)}
 limit("",60.0,20.0)?;
 let key=std::env::var("FIREBASE_API_KEY").map_err(|_|StatusCode::SERVICE_UNAVAILABLE)?;
 let response=client().post("https://identitytoolkit.googleapis.com/v1/accounts:lookup").query(&[("key",key)]).json(&json!({"idToken":token})).send().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 if !response.status().is_success(){return Err(StatusCode::UNAUTHORIZED)}
 let data:Value=response.json().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 let uid=data["users"].as_array().and_then(|a|a.first()).and_then(|u|u["localId"].as_str()).ok_or(StatusCode::UNAUTHORIZED)?;
 if uid.is_empty()||uid.len()>128||!uid.bytes().all(|b|b.is_ascii_alphanumeric()||b==b'_'||b==b'-')||data["users"][0]["disabled"]==true {return Err(StatusCode::UNAUTHORIZED)}
 limit(uid,30.0,3.0)?;
 Ok((uid.to_owned(),token.to_owned(),data["users"][0]["displayName"].as_str().unwrap_or("Unnamed user").to_owned()))
}
async fn firestore(token:&str,path:&str)->Result<Value,StatusCode>{
 let client=client();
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
 let (uid,token,_)=identity(&headers).await?;
 Ok(Json(firestore(&token,&format!("users/{uid}/days")).await?))
}
async fn admin(headers:HeaderMap)->Result<Json<Value>,StatusCode>{
 let (uid,token,_)=identity(&headers).await?;
 if uid!="zrQLT0w3qQTRJ2vDdhv9yrg6STE3"{return Err(StatusCode::FORBIDDEN)}
 let raw=firestore(&token,"sharedReports").await?;
 let mut docs=Vec::new();
 for d in raw["documents"].as_array().into_iter().flatten(){
  let f=&d["fields"];
  if f["consent"]["booleanValue"]!=true{continue}
  let mut fields=json!({});
  for key in ["username","daily","weekly","monthly","updatedAt","consent"]{fields[key]=f[key].clone()}
  if f["notesConsent"]["booleanValue"]==true{fields["notesConsent"]=f["notesConsent"].clone();fields["notes"]=f["notes"].clone();} docs.push(json!({"fields":fields}));
 }
 Ok(Json(json!({"documents":docs})))
}


const ROOT:&str="projects/activity-hq/databases/(default)/documents";
type Api=Result<Json<Value>,StatusCode>;
fn client()->reqwest::Client{
 reqwest::Client::builder().timeout(std::time::Duration::from_secs(20)).build().unwrap()
}
async fn read_one(token:&str,path:&str)->Result<Value,StatusCode>{
 let r=client().get(format!("https://firestore.googleapis.com/v1/{ROOT}/{path}")).bearer_auth(token).send().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 match r.status().as_u16(){
  404=>Ok(Value::Null),403=>Err(StatusCode::FORBIDDEN),
  200=>r.json().await.map_err(|_|StatusCode::BAD_GATEWAY),
  _=>Err(StatusCode::BAD_GATEWAY)
 }
}
async fn commit(token:&str,writes:Vec<Value>)->Result<(),StatusCode>{
 let r=client().post(format!("https://firestore.googleapis.com/v1/{ROOT}:commit")).bearer_auth(token).json(&json!({"writes":writes})).send().await.map_err(|_|StatusCode::BAD_GATEWAY)?;
 match r.status().as_u16(){
  200=>Ok(()),403=>Err(StatusCode::FORBIDDEN),409|412=>Err(StatusCode::CONFLICT),
  400=>if r.json::<Value>().await.unwrap_or_default()["error"]["status"]=="FAILED_PRECONDITION"{Err(StatusCode::CONFLICT)}else{Err(StatusCode::BAD_GATEWAY)},
  _=>Err(StatusCode::BAD_GATEWAY)
 }
}
fn date(s:&str)->Result<(u32,u32,u32),StatusCode>{
 let b=s.as_bytes();
 if b.len()!=10||b[4]!=b'-'||b[7]!=b'-'||!b.iter().enumerate().all(|(i,c)|i==4||i==7||c.is_ascii_digit()){return Err(StatusCode::BAD_REQUEST)}
 let (y,m,d)=(s[..4].parse().unwrap_or(0),s[5..7].parse().unwrap_or(0),s[8..].parse().unwrap_or(0));
 if y==0||d==0||d>days(y,m){return Err(StatusCode::BAD_REQUEST)}
 Ok((y,m,d))
}
fn days(y:u32,m:u32)->u32{
 match m{1|3|5|7|8|10|12=>31,4|6|9|11=>30,2=>28+u32::from(y%4==0&&(y%100!=0||y%400==0)),_=>0}
}
fn week(day:&str)->Result<Vec<String>,StatusCode>{
 let (mut y,mut m,mut d)=date(day)?;
 let mut out=vec![];
 for _ in 0..7{
  out.push(format!("{y:04}-{m:02}-{d:02}"));
  d-=1;
  if d==0{m-=1;if m==0{y-=1;m=12}d=days(y,m)}
 }
 Ok(out)
}
type Scores=std::collections::BTreeMap<String,f64>;
fn scores(raw:&Value)->Scores{
 let mut out=Scores::new();
 for doc in raw["documents"].as_array().into_iter().flatten(){
  if let (Some(name),Some(tasks))=(doc["name"].as_str(),doc["fields"]["tasks"]["arrayValue"]["values"].as_array()){
   let key=name.rsplit('/').next().unwrap_or("");
   if date(key).is_ok()&&tasks.len()==7&&tasks.iter().all(|v|v["booleanValue"].is_boolean()){
    out.insert(key.to_owned(),tasks.iter().filter(|v|v["booleanValue"]==true).count() as f64/7.0*100.0);
   }
  }
 }
 out
}
fn avg(values:Vec<f64>)->Option<f64>{
 if values.is_empty(){None}else{Some(values.iter().sum::<f64>()/values.len() as f64)}
}
fn summary(s:&Scores,day:&str)->Result<Value,StatusCode>{
 let w=week(day)?;
 Ok(json!({"daily":s.get(day),"weekly":avg(w.iter().filter_map(|d|s.get(d).copied()).collect()),"monthly":avg(s.iter().filter(|(d,_)|d.starts_with(&day[..7])).map(|(_,v)|*v).collect()),"daysLogged":s.len(),"perfectDays":s.values().filter(|v|**v==100.0).count()}))
}
#[derive(Deserialize)]
struct AnalyticsInput{day:String}
async fn analytics(headers:HeaderMap,Json(input):Json<AnalyticsInput>)->Api{
 let (uid,token,_)=identity(&headers).await?;
 date(&input.day)?;
 Ok(Json(summary(&scores(&firestore(&token,&format!("users/{uid}/days")).await?),&input.day)?))
}
fn pref(uid:&str)->String{format!("users/{uid}/settings/privacy")}
fn choice(p:&Value)->&str{
 match p["fields"]["choice"]["stringValue"].as_str(){Some("share_notes")=>"share_notes",Some("share")=>"share",Some("private")=>"private",_=>"pending"}
}
fn preference(uid:&str,c:&str,p:&Value)->Value{
 let guard=if p.is_null(){json!({"exists":false})}else{json!({"updateTime":p["updateTime"]})};
 json!({"update":{"name":format!("{ROOT}/{}",pref(uid)),"fields":{"choice":{"stringValue":c},"version":{"integerValue":"1"}}},"updateMask":{"fieldPaths":["choice","version"]},"currentDocument":guard})
}
fn shared(c:&str)->bool{matches!(c,"share"|"share_notes")}
fn note_fields(raw:&Value)->serde_json::Map<String,Value>{
 let mut out=serde_json::Map::new();
 for doc in raw["documents"].as_array().into_iter().flatten(){
  let day=doc["name"].as_str().unwrap_or("").rsplit('/').next().unwrap_or("");
  if let Some(n)=doc["fields"]["notes"]["stringValue"].as_str(){if date(day).is_ok()&&!n.trim().is_empty(){out.insert(day.to_owned(),json!({"stringValue":n}));}}
 }out
}
fn with_notes(mut r:Value,c:&str,notes:serde_json::Map<String,Value>)->Value{
 if c=="share_notes"{r["update"]["fields"]["notesConsent"]=json!({"booleanValue":true});r["update"]["fields"]["notes"]=json!({"mapValue":{"fields":notes}});}
 r
}
fn report(uid:&str,user:&str,a:&Value)->Value{
 let metric=|k:&str|json!({"doubleValue":a[k].as_f64().unwrap_or(-1.0)});
 json!({"update":{"name":format!("{ROOT}/sharedReports/{uid}"),"fields":{
 "username":{"stringValue":user},"consent":{"booleanValue":true},
 "daily":metric("daily"),"weekly":metric("weekly"),"monthly":metric("monthly")}},
 "updateTransforms":[{"fieldPath":"updatedAt","setToServerValue":"REQUEST_TIME"}]})
}
async fn privacy(headers:HeaderMap)->Api{
 let (uid,t,_)=identity(&headers).await?;
 let p=read_one(&t,&pref(&uid)).await?;
 if !shared(choice(&p)){
  let old=read_one(&t,&format!("sharedReports/{uid}")).await?;
  if !old.is_null(){
   if read_one(&t,&pref(&uid)).await?["updateTime"]!=p["updateTime"]{return Err(StatusCode::CONFLICT)}
   if p.is_null()&&old["fields"]["consent"]["booleanValue"]==true{
    commit(&t,vec![preference(&uid,"share",&p)]).await?;
    return Ok(Json(json!({"choice":"share"})))
   }
   commit(&t,vec![json!({"delete":format!("{ROOT}/sharedReports/{uid}"),"currentDocument":{"updateTime":old["updateTime"]}})]).await?;
  }
 }
 Ok(Json(json!({"choice":choice(&p)})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct PrivacyInput{choice:String,today:Option<String>}
async fn set_privacy(headers:HeaderMap,Json(input):Json<PrivacyInput>)->Api{
 let (uid,t,user)=identity(&headers).await?;
 let p=read_one(&t,&pref(&uid)).await?;
 let c=match input.choice.as_str(){
  "sync" if !shared(choice(&p))=>return Ok(Json(json!({"choice":choice(&p)}))),
  "sync"=>choice(&p),"share"=>"share","share_notes"=>"share_notes","pending"=>"pending","private"=>"private",_=>return Err(StatusCode::BAD_REQUEST)
 };
 let action=if shared(c){
  let day=input.today.ok_or(StatusCode::BAD_REQUEST)?;
  date(&day)?;
  let raw=firestore(&t,&format!("users/{uid}/days")).await?;
  let s=scores(&raw);
  with_notes(report(&uid,&user,&summary(&s,&day)?),c,note_fields(&raw))
 }else{json!({"delete":format!("{ROOT}/sharedReports/{uid}")})};
 commit(&t,vec![preference(&uid,c,&p),action]).await?;
 Ok(Json(json!({"choice":c})))
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RecordInput{day:String,tasks:[bool;7],notes:String,today:Option<String>,#[serde(default)] create_only:bool}
async fn save_record(headers:HeaderMap,Json(input):Json<RecordInput>)->Api{
 let (uid,t,user)=identity(&headers).await?;
 date(&input.day)?;
 if input.notes.len()>100000{return Err(StatusCode::BAD_REQUEST)}
 let values:Vec<Value>=input.tasks.iter().map(|v|json!({"booleanValue":v})).collect();
 let completed=input.tasks.iter().filter(|&&v|v).count();
 let percentage=completed as f64/7.0*100.0;
 let mut write=json!({"update":{"name":format!("{ROOT}/users/{uid}/days/{}",input.day),"fields":{"tasks":{"arrayValue":{"values":values}},"notes":{"stringValue":input.notes}}},"updateMask":{"fieldPaths":["tasks","notes"]}});
 if input.create_only{write["currentDocument"]=json!({"exists":false})}
 let p=read_one(&t,&pref(&uid)).await?;
 let mut writes=vec![write];
 if shared(choice(&p)){
  let day=input.today.ok_or(StatusCode::BAD_REQUEST)?;
  date(&day)?;
  let raw=firestore(&t,&format!("users/{uid}/days")).await?;
  let mut s=scores(&raw);
  s.insert(input.day,percentage);
  let c=choice(&p);let mut notes=note_fields(&raw);if input.notes.trim().is_empty(){notes.remove(&input.day);}else{notes.insert(input.day.clone(),json!({"stringValue":input.notes}));}
  writes.push(preference(&uid,c,&p));
  writes.push(with_notes(report(&uid,&user,&summary(&s,&day)?),c,notes));
 }
 commit(&t,writes).await?;
 Ok(Json(json!({"saved":true,"completed":completed,"total":7,"percentage":percentage,"choice":choice(&p)})))
}
#[tokio::main]
async fn main(){
 checks().await;
 let cors=CorsLayer::new().allow_origin([
  HeaderValue::from_static("https://logesh-progress.github.io"),
  HeaderValue::from_static("https://activityhq.pages.dev"),
 ]).allow_methods([Method::GET,Method::POST]).allow_headers([header::AUTHORIZATION,header::CONTENT_TYPE]);
 let app=Router::new().route("/health",get(health)).route("/api/score",post(score)).route("/api/records",get(records).post(save_record)).route("/api/admin/reports",get(admin)).route("/api/analytics",post(analytics)).route("/api/privacy",get(privacy).post(set_privacy)).layer(axum::extract::DefaultBodyLimit::max(640*1024)).layer(axum::middleware::from_fn(protect)).layer(cors);
 let port=std::env::var("PORT").unwrap_or_else(|_|"10000".into());
 let listener=tokio::net::TcpListener::bind(format!("0.0.0.0:{port}")).await.unwrap();
 axum::serve(listener,app).await.unwrap();
}

async fn checks(){
 let now=Instant::now();
 let mut b=Bucket{remaining:1.0,last:now};
 assert!(b.take(now,1.0,1.0));
 assert!(!b.take(now,1.0,1.0));
 assert!(b.take(now+std::time::Duration::from_secs(1),1.0,1.0));
 let mut bad=HeaderMap::new();
 bad.insert(header::AUTHORIZATION,HeaderValue::from_static("Bearer malformed"));
 assert_eq!(identity(&bad).await.unwrap_err(),StatusCode::UNAUTHORIZED);
 let h=HeaderMap::new();
 assert_eq!(identity(&h).await.unwrap_err(),StatusCode::UNAUTHORIZED);
 assert_eq!(admin(h.clone()).await.unwrap_err(),StatusCode::UNAUTHORIZED);
 assert_eq!(privacy(h).await.unwrap_err(),StatusCode::UNAUTHORIZED);
 assert!(date("2025-02-29").is_err()&&date("../private").is_err());
 assert_eq!(week("2024-03-01").unwrap()[1],"2024-02-29");
 assert_eq!(choice(&Value::Null),"pending");
 assert!(serde_json::from_value::<PrivacyInput>(json!({"choice":"share","uid":"other"})).is_err());
 assert!(serde_json::from_value::<RecordInput>(json!({"day":"2024-02-01","notes":"","tasks":[true]})).is_err());
 let a=summary(&Scores::from([("2024-02-29".into(),100.0),("2024-03-01".into(),0.0)]),"2024-03-01").unwrap();
 assert_eq!(a["weekly"],50.0);
 assert_eq!(a["monthly"],0.0);
 let r=report("test","test",&a);
 assert_eq!(r["update"]["fields"].as_object().unwrap().len(),5);
 assert!(r["update"]["fields"].get("notes").is_none());
 assert_eq!(preference("test","share",&json!({"updateTime":"t"}))["currentDocument"]["updateTime"],"t");
}
#[tokio::test]
async fn security_and_reports(){checks().await}
