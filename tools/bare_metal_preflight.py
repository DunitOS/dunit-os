#!/usr/bin/env python3
"""Collect read-only Linux hints for choosing a Dunit bare-metal reference PC."""

import argparse
import json
from pathlib import Path
import platform
import re


DMI_MODEL_FIELDS = (
    "sys_vendor", "product_name", "product_version", "board_vendor", "board_name", "board_version",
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


def resolved_path(device):
    try:
        return device.resolve(strict=True)
    except (OSError, RuntimeError):
        return None


def nearest_ancestor(path, names):
    if path is None:
        return None
    return next((part for part in reversed(path.parts) if part in names), None)


def pci_inventory(sysfs, i2c_controllers):
    inventory = {name: [] for name in (
        "ahci", "e1000_82540em", "display", "xhci", "nvme", "raid_vmd",
        "audio", "ethernet", "wifi_candidates", "i2c",
    )}
    class_groups = {
        0x0104: "raid_vmd",
        0x0200: "ethernet",
        0x0280: "wifi_candidates",
        0x0401: "audio",
        0x0403: "audio",
        0x0480: "audio",
        0x0C05: "i2c",
    }
    for device in entries(sysfs / "bus/pci/devices", "*"):
        pci_class = read_int(device / "class", base=16)
        class_subclass = pci_class >> 8 if pci_class is not None else None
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

        group = class_groups.get(class_subclass)
        if pci_class == 0x010802 or details["linux_driver"] == "nvme":
            group = "nvme"
        elif details["linux_driver"] == "vmd":
            group = "raid_vmd"
        elif class_subclass == 0x0C80 and device.name in i2c_controllers:
            group = "i2c"
        if group is not None:
            class_code = f"0x{pci_class:06x}" if pci_class is not None else None
            inventory[group].append({**details, "class": class_code})
    return inventory


def block_geometry(device):
    # Linux reports /sys/block/*/size in 512-byte units even on 4Kn media.
    sectors_512 = read_int(device / "size")
    return {
        "logical_sector_bytes": read_int(device / "queue/logical_block_size"),
        "capacity_bytes": sectors_512 * 512 if sectors_512 is not None else None,
        "linux_read_only": read_int(device / "ro"),
    }


def ahci_disks(sysfs, controllers):
    controller_addresses = {controller["address"] for controller in controllers}
    disks = []
    for device in entries(sysfs / "block", "sd*"):
        if read_int(device / "device/type") != 0:
            continue
        controller = nearest_ancestor(resolved_path(device), controller_addresses)
        if controller is not None:
            disks.append({
                "linux_name": device.name,
                "controller_address": controller,
                **block_geometry(device),
            })
    return disks


def nvme_namespaces(sysfs, controllers, raid_vmd):
    controller_addresses = {controller["address"] for controller in controllers}
    vmd_addresses = {device["address"] for device in raid_vmd if device["linux_driver"] == "vmd"}
    namespaces = []
    for device in entries(sysfs / "block", "nvme*n*"):
        if re.fullmatch(r"nvme[0-9]+n[0-9]+", device.name) is None:
            continue
        path = resolved_path(device)
        controller = nearest_ancestor(path, controller_addresses)
        if controller is None:
            path = resolved_path(device / "device")
            controller = nearest_ancestor(path, controller_addresses)
        namespaces.append({
            "linux_name": device.name,
            "namespace_id": read_int(device / "nsid"),
            "controller_address": controller,
            "vmd_address": nearest_ancestor(path, vmd_addresses),
            "physical_sector_bytes": read_int(device / "queue/physical_block_size"),
            **block_geometry(device),
        })
    return namespaces


def hda_codecs(sysfs, controllers):
    addresses = {device["address"] for device in controllers}
    codecs = []
    for device in entries(sysfs / "bus/hdaudio/devices", "*"):
        vendor_id = read_text(device / "vendor_id")
        if vendor_id is not None:
            codecs.append({
                "linux_name": device.name,
                "controller_address": nearest_ancestor(resolved_path(device), addresses),
                "vendor_id": vendor_id,
                "subsystem_id": read_text(device / "subsystem_id"),
                "revision_id": read_text(device / "revision_id"),
                "chip_name": read_text(device / "chip_name"),
                "linux_driver": driver_name(device),
            })
    return codecs


def acpi_info(device):
    firmware = device / "firmware_node"
    path = read_text(firmware / "path")
    hid = read_text(firmware / "hid")
    modalias = read_text(firmware / "modalias") or ""
    aliases = modalias.removeprefix("acpi:").split(":") if modalias.startswith("acpi:") else []
    ids = [value for value in aliases if re.fullmatch(r"[A-Z0-9_]{1,8}", value) and value != hid]
    if path is not None or hid is not None or ids:
        return {"path": path, "hid": hid, "compatible_ids": ids}
    return None


def i2c_adapters(sysfs):
    pci_addresses = {device.name for device in entries(sysfs / "bus/pci/devices", "*")}
    adapters = []
    for device in entries(sysfs / "bus/i2c/devices", "i2c-*"):
        if re.fullmatch(r"i2c-[0-9]+", device.name) is None:
            continue
        path = resolved_path(device)
        if path is None:
            continue
        address = nearest_ancestor(path, pci_addresses)
        acpi = acpi_info(device) or acpi_info(path.parent)
        if acpi is None and address is not None:
            acpi = acpi_info(sysfs / "bus/pci/devices" / address)
        adapters.append({
            "linux_name": device.name,
            "name": read_text(device / "name"),
            "controller_address": address,
            "controller_linux_driver": driver_name(path.parent),
            "acpi": acpi,
        })
    return adapters


def i2c_hid_devices(sysfs, adapters):
    by_name = {adapter["linux_name"]: adapter for adapter in adapters}
    devices = []
    for device in entries(sysfs / "bus/i2c/devices", "*"):
        if device.name in by_name:
            continue
        acpi = acpi_info(device)
        driver = driver_name(device)
        hid_ids = []
        for child in entries(device, "0018:*"):
            # BUS_I2C plus four hexadecimal digits each for the vendor and product.
            match = re.fullmatch(r"0018:([0-9A-Fa-f]{4}):([0-9A-Fa-f]{4})\.[0-9A-Fa-f]+", child.name)
            if match is not None:
                vendor, product = match.groups()
                hid_ids.append({"vendor": vendor.lower(), "product": product.lower()})
        acpi_hid = acpi is not None and (
            acpi["hid"] == "PNP0C50" or "PNP0C50" in acpi["compatible_ids"]
        )
        if not ((driver or "").startswith("i2c_hid") or acpi_hid or hid_ids):
            continue
        adapter_name = nearest_ancestor(resolved_path(device), by_name)
        # Seven-bit numeric client names encode the slave address. ACPI names
        # and flag-encoded Linux client names do not use this format.
        address = re.fullmatch(r"[0-9]+-(00[0-7][0-9a-f])", device.name)
        devices.append({
            "linux_name": device.name,
            "linux_driver": driver,
            "adapter": adapter_name,
            "controller_address": by_name[adapter_name]["controller_address"] if adapter_name else None,
            "slave_address": int(address[1], 16) if address is not None else None,
            "acpi": acpi,
            "hid_ids": hid_ids,
        })
    return devices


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
        controller = nearest_ancestor(resolved_path(device), addresses)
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
    i2c = i2c_adapters(sysfs)
    pci = pci_inventory(sysfs, {adapter["controller_address"] for adapter in i2c})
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
        "nvme_namespaces": nvme_namespaces(sysfs, pci["nvme"], pci["raid_vmd"]),
        "hda_codecs": hda_codecs(sysfs, pci["audio"]),
        "i2c_adapters": i2c,
        "i2c_hid_devices": i2c_hid_devices(sysfs, i2c),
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
