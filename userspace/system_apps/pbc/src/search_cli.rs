//! Ordinary read-only operations; never asks init for a grant or executes a recipe.
use super::{d,digest,format,search,verify_file,File,Handle,Result};
pub(super) fn handles(arg:Option<&str>)->bool{matches!(arg,Some("-s"|"--search"|"--verify-source"|"--help"))}
pub(super) fn run()->Result<()>{
    let catalog=search::Snapshot::parse(search::INDEX)?;
    match d::arg(1){
        Some("--help") if d::argc()==2=>{
            d::println("pbc -s QUERY | --search QUERY | --verify-source NAME ARCHIVE");
            if cfg!(feature="release-discovery"){d::println("Offline discovery only; install, remove, update and network fetch unavailable.")}
        }
        Some("--search"|"-s")=>{
            let query=search::query((2..d::argc()).map(|i|d::arg(i).unwrap_or("")))?;
            let hits=catalog.search(&query)?;
            d::println(&format!("pbc: offline {}@{}; {} recipe match(es)",catalog.origin,catalog.commit,hits.len()));
            for r in hits{
                d::println(&format!("{}/{} {} [{}] recipe-only",catalog.origin,r.name,r.version,r.targets));
                d::println(r.description);
            }
        }
        Some("--verify-source") if d::argc()==4=>{
            let recipe=catalog.lookup(d::arg(2).ok_or("missing package")?).ok_or("package not in snapshot")?;
            if recipe.kind!="archive"{return Err("git recipe; no archive SHA-256")}
            let source=Handle::open_read(d::arg(3).ok_or("missing archive")?)?;
            let size=source.regular_size()?;
            if !(1..=256*1024*1024).contains(&size){return Err("archive verification size limit")}
            verify_file(&source,&File{size,sha:digest(recipe.source_pin)?})?;
            d::println(&format!("pbc: verified {} source archive, {} bytes; not installed",recipe.name,size));
        }
        _=>return Err("use pbc -s QUERY or --verify-source NAME ARCHIVE"),
    }
    Ok(())
}
