"""Exact compact C SDK/tool inputs shared by the two closed zlib fixtures."""
import json,sys
from pathlib import Path
HERE=Path(__file__).resolve().parent
sys.path.insert(0,str(HERE.parents[1]))
from pack_pbc_source_live import check

SDK_PIN="10cd7e3b53c34959f69727e8323ef6db16a2eb1a11c2389dbf637fe0733e5f4b"
INVENTORY_PIN="ecf43a1bd2b851c699dfdc82c022e0b0e992eb709a6a0bd781f717123b0c64b6"
TOOLS={
    "clang":("clang-v7",68510600,"92833b69842380f9c8dd0368ed230e67238c76e51b118949d246bd8bb7bdec20"),
    "ld.lld":("ld.lld-v6",41485960,"089254bc755cdceffda157952251a126abef01ea27b59bac41eaf69171ad8273"),
    "llvm-ar":("llvm-ar-v2",8273928,"a7100803612c2ea99b91477fbaf84059b525cbbab5a724a3d945738bcbabf06e"),
}
def sdk_entries(restore,sdk_inventory):
    extras={}
    inventory=json.loads(check(sdk_inventory,SDK_PIN,128*1024))
    if len(inventory)!=560:raise ValueError("SDK inventory")
    strict=restore/"unpacked/sdk-sysroot-static"
    resource=restore/"unpacked/llvm/LLVM-23.1.5-Linux-X64/lib/clang/23/include"
    builtins=restore/"unpacked/packages/builtins/libclang_rt.builtins-x86_64.a"
    for row in inventory:
        dest=row["path"]
        if dest.startswith("/clang-res/include/"):file=resource/dest.removeprefix("/clang-res/include/")
        elif dest=="/clang-sdk/lib/libclang_rt.builtins-x86_64.a":file=builtins
        elif dest.startswith("/clang-sdk/"):file=strict/dest.removeprefix("/clang-sdk/")
        else:raise ValueError("SDK path")
        extras[dest]=check(file,row["sha256"],16*1024*1024)
    for name,(leaf,size,pin) in TOOLS.items():
        extras["/app/"+name]=check(restore/"clang-native-fixture"/leaf,pin,size,True)
    return extras
