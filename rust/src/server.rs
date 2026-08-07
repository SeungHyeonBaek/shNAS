use crate::{auth, config::Config, db, files, paths};
use anyhow::Result;
use axum::{body::Body, extract::{ConnectInfo, Query, State}, http::{HeaderMap, HeaderValue, StatusCode}, response::{IntoResponse, Response}, routing::{get, post}, Json, Router};
use serde_json::{json, Value};
use std::{collections::HashMap, net::SocketAddr, path::PathBuf, sync::Arc};
use tokio::fs;

#[derive(Clone)] pub struct AppState { pub config: Arc<Config> }

async fn health() -> Response { let mut r=(StatusCode::OK,Json(json!({"status":"ok","version":"2.1"}))).into_response();auth::apply_common_headers(r.headers_mut());r }

async fn login(State(s):State<AppState>,connect:ConnectInfo<SocketAddr>,headers:HeaderMap,body:Json<auth::LoginRequest>)->Response {auth::login(s.config,connect,headers,body).await}

async fn me(State(s):State<AppState>,headers:HeaderMap)->Response {match auth::authenticate(&s.config,&headers,false,false,"/api/v2/me"){Ok(user)=>match files::capabilities_me(&s.config,&user){Ok(v)=>auth::v2_ok(v),Err(_)=>auth::v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR)},Err(r)=>r}}
async fn capabilities(State(s):State<AppState>)->Response {match auth::capabilities(&s.config){Ok(v)=>auth::v2_ok(v),Err(_)=>auth::v2_error("internal-error",StatusCode::INTERNAL_SERVER_ERROR)}}

async fn files_list(State(s):State<AppState>,headers:HeaderMap,Query(q):Query<HashMap<String,String>>)->Response {
    let user=match auth::authenticate(&s.config,&headers,false,true,"/api/v2/files/list"){Ok(v)=>v,Err(r)=>return r};let scope=q.get("scope").map(String::as_str).unwrap_or("home");let path=q.get("path").map(String::as_str).unwrap_or("");let paged=q.get("paged").is_some_and(|v|v=="1");let cursor=q.get("cursor").map(String::as_str).unwrap_or("");let limit=q.get("limit").and_then(|v|v.parse().ok()).unwrap_or(300);
    match files::list_directory(&s.config,&user,scope,path,cursor,limit,paged){Ok(v)=>auth::v2_ok(v),Err(e)=>{let code=e.to_string();let status=if code.contains("cursor")||code.contains("path"){StatusCode::BAD_REQUEST}else if code.contains("forbidden")||code.contains("scope"){StatusCode::FORBIDDEN}else{StatusCode::NOT_FOUND};auth::v2_error(&code,status)}}
}
async fn file_transfer(State(s):State<AppState>,headers:HeaderMap,Query(q):Query<HashMap<String,String>>,download:bool,path_name:&'static str)->Response {
    let user=match auth::authenticate(&s.config,&headers,false,true,path_name){Ok(v)=>v,Err(r)=>return r};let scope=q.get("scope").map(String::as_str).unwrap_or("home");let path=q.get("path").map(String::as_str).unwrap_or("");files::touch_metadata(&s.config,&user,scope,path);match files::accel_response(&s.config,&user,scope,path,download){Ok(r)=>r,Err(_)=>auth::v2_error("not-found",StatusCode::NOT_FOUND)}
}
async fn download(state:State<AppState>,headers:HeaderMap,q:Query<HashMap<String,String>>)->Response{file_transfer(state,headers,q,true,"/api/v2/files/download").await}
async fn preview(state:State<AppState>,headers:HeaderMap,q:Query<HashMap<String,String>>)->Response{file_transfer(state,headers,q,false,"/api/v2/files/preview").await}
async fn storage(State(s):State<AppState>,headers:HeaderMap,Query(q):Query<HashMap<String,String>>)->Response{let user=match auth::authenticate(&s.config,&headers,false,true,"/api/v2/storage"){Ok(v)=>v,Err(r)=>return r};let scope=q.get("scope").map(String::as_str).unwrap_or("home");match files::storage_summary(&s.config,&user,scope){Ok(v)=>auth::v2_ok(v),Err(_)=>auth::v2_error("forbidden",StatusCode::FORBIDDEN)}}
async fn info(State(s):State<AppState>,headers:HeaderMap,Query(q):Query<HashMap<String,String>>)->Response{let _user=match auth::authenticate(&s.config,&headers,false,true,"/api/v2/info"){Ok(v)=>v,Err(r)=>return r};auth::v2_ok(json!({"version":"2.1","scope":q.get("scope").map(String::as_str).unwrap_or("home")}))}
async fn logout(State(s):State<AppState>,headers:HeaderMap)->Response{let user=match auth::authenticate(&s.config,&headers,true,false,"/api/v2/logout"){Ok(v)=>v,Err(r)=>return r};if let Ok(conn)=db::open(&s.config.db){let _=conn.execute("UPDATE sessions SET revoked=1 WHERE id=? AND user_id=?",rusqlite::params![user.sid,user.id]);}let mut r=auth::v2_ok(json!({"logged_out":true}));r.headers_mut().append("set-cookie",HeaderValue::from_static("nas_session=; Max-Age=0; HttpOnly; SameSite=Strict; Path=/"));r.headers_mut().append("set-cookie",HeaderValue::from_static("nas_csrf=; Max-Age=0; SameSite=Strict; Path=/"));r}

async fn static_asset(State(s):State<AppState>,axum::extract::Path(path):axum::extract::Path<String>)->Response{serve_static(&s.config.static_root.join(path),false).await}
async fn root(State(s):State<AppState>)->Response{serve_static(&s.config.static_root.join("index.html"),true).await}
async fn legacy(State(s):State<AppState>)->Response{serve_static(&s.config.static_root.join("legacy.html"),true).await}
async fn serve_static(path:&PathBuf,no_store:bool)->Response{match fs::read(path).await{Ok(body)=>{let mime=mime_guess::from_path(path).first_raw().unwrap_or("application/octet-stream");let mut r=Response::new(Body::from(body));*r.status_mut()=StatusCode::OK;r.headers_mut().insert("content-type",HeaderValue::from_str(mime).unwrap_or(HeaderValue::from_static("application/octet-stream")));auth::apply_common_headers(r.headers_mut());if !no_store{r.headers_mut().insert("cache-control",HeaderValue::from_static("public, max-age=3600"));}r},Err(_)=>StatusCode::NOT_FOUND.into_response()}}

pub async fn run() -> Result<()> {
    let config=Arc::new(Config::load()?);let conn=db::open(&config.db)?;db::require_current_schema(&conn)?;drop(conn);std::fs::create_dir_all(config.root.join("shared")).ok();std::fs::create_dir_all(config.root.join("homes")).ok();
    let addr=(config.host,config.port);let state=AppState{config};
    let app=Router::new()
        .route("/api/health",get(health))
        .route("/api/v2/login",post(login)).route("/api/login",post(login))
        .route("/api/v2/me",get(me)).route("/api/v2/capabilities",get(capabilities))
        .route("/api/v2/files/list",get(files_list)).route("/api/v2/files/download",get(download)).route("/api/v2/files/preview",get(preview))
        .route("/api/v2/storage",get(storage)).route("/api/v2/info",get(info)).route("/api/v2/version",get(info)).route("/api/v2/logout",post(logout))
        .route("/assets/{*path}",get(static_asset)).route("/legacy",get(legacy)).route("/",get(root)).with_state(state);
    let listener=tokio::net::TcpListener::bind(addr).await?;axum::serve(listener,app.into_make_service_with_connect_info::<SocketAddr>()).await?;Ok(())
}
