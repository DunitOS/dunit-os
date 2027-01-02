//! Ordinary package discovery and source verification; PBC receives no grants or build authority.
use super::{d,digest,format,search,verify_file,File,Handle,Result,ui::{self,Tone}};
pub(super) fn handles(arg:Option<&str>)->bool{matches!(arg,Some("-s"|"--search"|"--verify-source"|"--fetch-source"|"--help"))}
pub(super) fn run()->Result<()>{
    let catalog=search::Snapshot::parse(search::INDEX)?;
    match d::arg(1){
        Some("--help") if d::argc()==2=>{
            ui::title();
            ui::line(Tone::Info,"  Discover     pbc -s QUERY | --search QUERY");
            ui::line(Tone::Info,"  Verify       pbc --verify-source NAME ARCHIVE");
            ui::line(Tone::Info,"  Acquire      pbc --fetch-source NAME");
            if cfg!(feature="release-discovery"){ui::line(Tone::Detail,"  No install, remove or update in this image. HTTPS source fetch requires a reviewed route.")}
        }
        Some("--search"|"-s")=>{
            let query=search::query((2..d::argc()).map(|i|d::arg(i).unwrap_or("")))?;
            let hits=catalog.search(&query)?;
            ui::title();
            ui::line(Tone::Info,&format!("pbc: offline {}@{}; {} recipe match(es)",catalog.origin,catalog.commit,hits.len()));
            for r in hits{
                ui::package(&format!("{}/{} {} [{}] recipe-only",catalog.origin,r.name,r.version,r.targets),r.description);
            }
        }
        Some("--fetch-source") if d::argc()==3=>super::fetch_source::acquire(&catalog,d::arg(2).ok_or("missing package")?)?,
        Some("--verify-source") if d::argc()==4=>{
            let recipe=catalog.lookup(d::arg(2).ok_or("missing package")?).ok_or("package not in snapshot")?;
            if recipe.kind!="archive"{return Err("git recipe; no archive SHA-256")}
            let source=Handle::open_read(d::arg(3).ok_or("missing archive")?)?;
            let size=source.regular_size()?;
            if !(1..=256*1024*1024).contains(&size){return Err("archive verification size limit")}
            ui::title();
            ui::phase(1,1,&format!("Verify {} source archive ({size} bytes)",recipe.name));
            verify_file(&source,&File{size,sha:digest(recipe.source_pin)?})?;
            ui::line(Tone::Success,&format!("pbc: verified {} source archive, {} bytes; not installed",recipe.name,size));
        }
        _=>return Err("use pbc --help"),
    }
    Ok(())
}
