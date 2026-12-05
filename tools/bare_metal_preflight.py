#!/usr/bin/env python3
"""Collect read-only Linux hints for choosing a Dunit bare-metal reference PC."""

import argparse
import json
from pathlib import Path
import platform


DMI_MODEL_FIELDS = (
    "sys_vendor", "product_name", "board_vendor", "board_name", "board_version",
    "bios_vendor", "bios_version", "bios_date",
)


def read_text(path):
    try:
        return path.read_text(encoding="utf-8").strip() or None
    except (OSError, UnicodeError):
        return None


def read_int(path, base=10):
    value = read_text(path)
    try:
        return int(value, base) if value is not None else None
    except ValueError:
        return None


def entries(path, pattern):
    try:
        return sorted(path.glob(pattern))
    except OSError:
        return []


def driver_name(device):
    try:
        return (device / "driver").readlink().name
    except OSError:
        return None


def pci_inventory(sysfs):
    inventory = {"ahci": [], "e1000_82540em": [], "display": [], "xhci": []}
    for device in entries(sysfs / "bus/pci/devices", "*"):
        pci_class = read_int(device / "class", base=16)
        vendor = read_text(device / "vendor")
        product = read_text(device / "device")
        details = {
            "address": device.name,
            "vendor": vendor,
            "device": product,
            "subsystem_vendor": read_text(device / "subsystem_vendor"),
            "subsystem_device": read_text(device / "subsystem_device"),
            "linux_driver": driver_name(device),
        }
        if pci_class == 0x010601:
            inventory["ahci"].append(details)
        elif pci_class == 0x0C0330:
            inventory["xhci"].append(details)
        elif pci_class is not None and pci_class >> 16 == 0x03:
            inventory["display"].append(details)

        if vendor == "0x8086" and product == "0x100e":
            details = dict(details, linux_irq=read_int(device / "irq"))
            details["linux_msi_irqs"] = [
                int(irq.name) for irq in entries(device / "msi_irqs", "*") if irq.name.isdecimal()
            ]
            inventory["e1000_82540em"].append(details)
    return inventory


def ahci_disks(sysfs, controllers):
    controller_addresses = {controller["address"] for controller in controllers}
    disks = []
    for device in entries(sysfs / "block", "sd*"):
        if read_int(device / "device/type") != 0:
            continue
        try:
            device_path = device.resolve(strict=True)
        except (OSError, RuntimeError):
            continue
        controller = next(
            (part for part in reversed(device_path.parts) if part in controller_addresses), None
        )
        if controller is not None:
            # Linux reports /sys/block/*/size in 512-byte units even on 4Kn media.
            sectors_512 = read_int(device / "size")
            disks.append({
                "linux_name": device.name,
                "controller_address": controller,
                "logical_sector_bytes": read_int(device / "queue/logical_block_size"),
                "capacity_bytes": sectors_512 * 512 if sectors_512 is not None else None,
                "linux_read_only": read_int(device / "ro"),
            })
    return disks


def xhci_boot_hid_devices(sysfs, controllers):
    addresses = {controller["address"] for controller in controllers}
    kinds = {1: "keyboard", 2: "mouse"}
    devices = []
    for device in entries(sysfs / "bus/usb/devices", "*-*"):
        vendor = read_int(device / "idVendor", base=16)
        product = read_int(device / "idProduct", base=16)
        route = read_text(device / "devpath")
        if vendor is None or product is None or route is None:
            continue
        ports = route.split(".")
        if not all(port.isascii() and port.isdecimal() and int(port) > 0 for port in ports):
            continue
        try:
            device_path = device.resolve(strict=True)
        except (OSError, RuntimeError):
            continue
        controller = next((part for part in reversed(device_path.parts) if part in addresses), None)
        if controller is None:
            continue
        interfaces = []
        for interface in entries(device, f"{device.name}:*"):
            if (read_int(interface / "bInterfaceClass", base=16) != 3
                    or read_int(interface / "bInterfaceSubClass", base=16) != 1
                    or read_int(interface / "bAlternateSetting", base=16) != 0):
                continue
            kind = kinds.get(read_int(interface / "bInterfaceProtocol", base=16))
            number = read_int(interface / "bInterfaceNumber", base=16)
            if kind is not None and number is not None:
                interfaces.append({"number": number, "kind": kind})
        if interfaces:
            devices.append({
                "linux_name": device.name,
                "controller_address": controller,
                "vendor": f"{vendor:04x}",
                "product": f"{product:04x}",
                "port_route": route,
                "direct_root_port": len(ports) == 1,
                "boot_interfaces": interfaces,
            })
    return devices


def collect(sysfs):
    pci = pci_inventory(sysfs)
    cpu = sysfs / "devices/system/cpu"
    clock = sysfs / "devices/system/clocksource/clocksource0"
    dmi = sysfs / "class/dmi/id"
    com1 = []
    for tty in entries(sysfs / "class/tty", "ttyS*"):
        if read_int(tty / "port", base=16) == 0x3F8 and read_int(tty / "io_type") == 0:
            com1.append({"linux_name": tty.name, "linux_uart_type": read_int(tty / "type")})

    ps2 = []
    for device in entries(sysfs / "bus/serio/devices", "serio*"):
        serio_type = read_int(device / "id/type", base=16)
        if serio_type in (0x01, 0x06):
            ps2.append({"linux_name": device.name, "linux_driver": driver_name(device)})

    connected_displays = [
        connector.name for connector in entries(sysfs / "class/drm", "card*-*")
        if read_text(connector / "status") == "connected"
    ]
    return {
        "schema_version": 1,
        "scope": "linux_hardware_hints",
        "architecture": platform.machine(),
        "linux_dmi_model": {name: read_text(dmi / name) for name in DMI_MODEL_FIELDS},
        "efi_visible": (sysfs / "firmware/efi").is_dir(),
        "efi_platform_bits": read_int(sysfs / "firmware/efi/fw_platform_size"),
        "linux_hypervisor_type": read_text(sysfs / "hypervisor/type"),
        "linux_online_cpus": read_text(cpu / "online"),
        "linux_smt_active": read_int(cpu / "smt/active"),
        "linux_clocksource": read_text(clock / "current_clocksource"),
        "linux_available_clocksources": read_text(clock / "available_clocksource"),
        "pci": pci,
        "com1_io_port_candidates": com1,
        "ps2_serio_ports": ps2,
        "xhci_boot_hid_devices": xhci_boot_hid_devices(sysfs, pci["xhci"]),
        "linux_connected_drm_connectors": connected_displays,
        "ahci_disks": ahci_disks(sysfs, pci["ahci"]),
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.parse_args()
    sysfs = Path("/sys")
    if platform.system() != "Linux" or not (sysfs / "devices").is_dir():
        parser.error("requires Linux with sysfs mounted at /sys")
    print(json.dumps(collect(sysfs), indent=2))


if __name__ == "__main__":
    main()
