import json
from pathlib import Path
from tempfile import TemporaryDirectory
import unittest

from bare_metal_preflight import collect


class PreflightTest(unittest.TestCase):
    def setUp(self):
        directory = TemporaryDirectory()
        self.addCleanup(directory.cleanup)
        self.sysfs = Path(directory.name)

    def write(self, name, value):
        file = self.sysfs / name
        file.parent.mkdir(parents=True, exist_ok=True)
        file.write_text(f"{value}\n", encoding="utf-8")

    def disk(self, name, address, logical_sector_bytes):
        device = f"devices/pci0000:00/{address}/ata1/host0/target0:0:0/block/{name}"
        self.write(f"{device}/device/type", 0)
        self.write(f"{device}/queue/logical_block_size", logical_sector_bytes)
        self.write(f"{device}/size", 8192)
        block = self.sysfs / "block"
        block.mkdir(exist_ok=True)
        (block / name).symlink_to(f"../{device}")

    def test_ahci_ancestry_capacity_and_reference_nic_match(self):
        ahci = "0000:00:1f.2"
        nic = "0000:00:1f.3"
        other_nic = "0000:00:1f.4"
        pci = "bus/pci/devices"
        self.write(f"{pci}/{ahci}/class", "0x010601")
        self.write(f"{pci}/{nic}/vendor", "0x8086")
        self.write(f"{pci}/{nic}/device", "0x100e")
        self.write(f"{pci}/{nic}/irq", 11)
        self.write(f"{pci}/{nic}/msi_irqs/80", "msi")
        self.write(f"{pci}/{other_nic}/vendor", "0x8086")
        self.write(f"{pci}/{other_nic}/device", "0x10d3")
        self.disk("sda", ahci, 512)
        self.disk("sdb", ahci, 4096)
        self.disk("sdc", "0000:00:14.0", 512)

        report = collect(self.sysfs)
        disks = report["ahci_disks"]
        self.assertEqual([disk["linux_name"] for disk in disks], ["sda", "sdb"])
        self.assertEqual([disk["logical_sector_bytes"] for disk in disks], [512, 4096])
        self.assertEqual([disk["capacity_bytes"] for disk in disks], [4194304, 4194304])
        nics = report["pci"]["e1000_82540em"]
        self.assertEqual([device["address"] for device in nics], [nic])
        self.assertEqual(nics[0]["linux_irq"], 11)
        self.assertEqual(nics[0]["linux_msi_irqs"], [80])

    def test_missing_facts_and_no_unique_dmi_identifiers(self):
        self.write("class/dmi/id/product_name", "Reference model")
        self.write("class/dmi/id/bios_version", "V1")
        self.write("class/dmi/id/product_uuid", "SENSITIVE_UUID")
        self.write("class/dmi/id/product_serial", "SENSITIVE_PRODUCT_SERIAL")
        self.write("class/dmi/id/board_serial", "SENSITIVE_BOARD_SERIAL")

        report = collect(self.sysfs)
        self.assertFalse(report["efi_visible"])
        self.assertIsNone(report["efi_platform_bits"])
        self.assertEqual(report["com1_io_port_candidates"], [])
        self.assertEqual(report["linux_dmi_model"]["product_name"], "Reference model")
        self.assertEqual(report["linux_dmi_model"]["bios_version"], "V1")
        self.assertIsNone(report["linux_dmi_model"]["board_version"])
        self.assertNotIn("SENSITIVE", json.dumps(report))

    def test_xhci_hid_inventory_groups_interfaces_and_identifies_hub_routes(self):
        address = "0000:00:14.0"
        self.write(f"bus/pci/devices/{address}/class", "0x0c0330")
        usb = self.sysfs / "bus/usb/devices"
        usb.mkdir(parents=True)

        def add_device(controller, name, route, descriptors):
            path = f"devices/pci0000:00/{controller}/usb1/{name}"
            for key, value in (("idVendor", "1234"), ("idProduct", "abcd"),
                               ("devpath", route), ("serial", "SENSITIVE")):
                self.write(f"{path}/{key}", value)
            (usb / name).symlink_to(self.sysfs / path)
            for number, (subclass, protocol, alternate) in enumerate(descriptors):
                for key, value in (
                    ("bInterfaceClass", "03"), ("bInterfaceSubClass", subclass),
                    ("bInterfaceProtocol", protocol), ("bAlternateSetting", alternate),
                    ("bInterfaceNumber", f"{number:02x}"),
                ):
                    self.write(f"{path}/{name}:1.{number}/{key}", value)

        add_device(address, "1-2", "2", [("01", "01", "0"), ("01", "02", "0"),
                                         ("00", "00", "0"), ("01", "02", "1")])
        add_device(address, "1-3.5", "3.5", [("01", "01", "0")])
        add_device("0000:00:15.0", "1-4", "4", [("01", "01", "0")])

        devices = collect(self.sysfs)["xhci_boot_hid_devices"]
        self.assertEqual([device["linux_name"] for device in devices], ["1-2", "1-3.5"])
        self.assertEqual(devices[0]["boot_interfaces"],
                         [{"number": 0, "kind": "keyboard"}, {"number": 1, "kind": "mouse"}])
        self.assertTrue(devices[0]["direct_root_port"])
        self.assertFalse(devices[1]["direct_root_port"])
        self.assertNotIn("SENSITIVE", json.dumps(devices))


if __name__ == "__main__":
    unittest.main()
