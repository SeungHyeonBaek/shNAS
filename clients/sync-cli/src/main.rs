#[path = "../../../rust/src/sync_client.rs"]
mod sync_client;
mod pairing;

#[tokio::main]
async fn main() {
    let args=std::env::args().skip(1).collect::<Vec<_>>();
    let result=if args.first().is_some_and(|value|matches!(value.as_str(),"pair"|"unpair")){pairing::run(args).await}else{match pairing::load_for_sync(&args){Ok(token)=>sync_client::run_with_token(args,token).await,Err(error)=>Err(error)}};
    if let Err(error) = result {
        if error.to_string()=="help-requested"{return}
        eprintln!("shNAS Sync: {error}");
        // The desktop app offers to delete them after all.
        std::process::exit(if error.to_string().starts_with("sync-mass-deletion"){3}else{1});
    }
}
