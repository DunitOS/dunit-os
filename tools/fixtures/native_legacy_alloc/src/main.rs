//! Genuine legacy archive-root persistent filesystem admission test. Synthetic
//! CRC-valid bitmap fixture deliberately mislabels one actual live sector.
#![no_std]
#![no_main]
use libdunit::{self as d, EACCES};
const SENTINEL:&str="/persist/sentinel.bin";
const NEW_FILE:&str="/persist/new-file.bin";
fn check(ok:bool,code:i32) { if !ok { d::exit(code); } }
fn emit(msg:&[u8]) { check(d::write(1,msg)==msg.len() as isize,239); }
fn expect_bytes(path:&str, expected:&[u8;8],code:i32) {
    let fd=d::open(path,d::OPEN_READ);
    check(fd>=3,code);
    let mut bytes=[0u8;8];
    check(d::read(fd as usize,&mut bytes)==8 && &bytes==expected,code+1);
    check(d::close(fd as usize)==0,code+2);
}
#[dunit::main]
fn main()->dunit::Result<()> {
    let mode=d::arg(1).unwrap_or("");
    check(matches!(mode,"before"|"safe"|"clean"),200);
    expect_bytes(SENTINEL,b"ORIGINAL",201);
    let fd=d::open(NEW_FILE,d::OPEN_READ_WRITE|d::OPEN_CREATE);
    if mode=="safe" {
        check(fd==EACCES,204);
        check(d::open(SENTINEL,d::OPEN_READ_WRITE)==EACCES,205);
        check(d::unlink(SENTINEL)==EACCES,206);
        expect_bytes(SENTINEL,b"ORIGINAL",207);
        emit(b"[LEGACY-ALLOC] unsafe allocation metadata admitted read-only salvage; sentinel unchanged\n");
    } else {
        check(fd>=3,211);
        check(d::write(fd as usize,b"NEW-DATA")==8,212);
        check(d::fsync(fd as usize)==0 && d::close(fd as usize)==0,213);
        expect_bytes(NEW_FILE,b"NEW-DATA",214);
        if mode=="before" {
            // Negative baseline: two actual existing names now share the
            // same physical sector in this synthetic corrupt image.
            expect_bytes(SENTINEL,b"NEW-DATA",217);
            emit(b"[LEGACY-ALLOC-BEFORE] writable admission corrupted existing sentinel\n");
        } else {
            expect_bytes(SENTINEL,b"ORIGINAL",220);
            emit(b"[LEGACY-ALLOC] valid metadata allowed independent write; sentinel unchanged\n");
        }
    }
    Ok(())
}
