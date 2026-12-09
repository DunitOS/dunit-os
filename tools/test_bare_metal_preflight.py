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

    def link(self, name, target):
        link = self.sysfs / name
        link.parent.mkdir(parents=True, exist_ok=True)
        link.symlink_to(self.sysfs / target)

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
        self.write("class/dmi/id/product_version", "Board variant")
        self.write("class/dmi/id/bios_version", "V1")
        self.write("class/dmi/id/product_uuid", "SENSITIVE_UUID")
        self.write("class/dmi/id/product_serial", "SENSITIVE_PRODUCT_SERIAL")
        self.write("class/dmi/id/board_serial", "SENSITIVE_BOARD_SERIAL")

        report = collect(self.sysfs)
        self.assertFalse(report["efi_visible"])
        self.assertIsNone(report["efi_platform_bits"])
        self.assertEqual(report["com1_io_port_candidates"], [])
        self.assertEqual(report["linux_dmi_model"]["product_name"], "Reference model")
        self.assertEqual(report["linux_dmi_model"]["product_version"], "Board variant")
        self.assertEqual(report["linux_dmi_model"]["bios_version"], "V1")
        self.assertIsNone(report["linux_dmi_model"]["board_version"])
        self.assertNotIn("SENSITIVE", json.dumps(report))

    def test_laptop_pci_audio_and_nvme_behind_vmd(self):
        vmd = "0000:00:0e.0"
        nvme = "10000:e1:00.0"
        hda = "0000:00:1f.3"
        dsp = "0000:00:1f.4"
        ethernet = "0000:00:1f.6"
        wifi = "0000:00:14.3"
        pcie = "devices/pci0000:00"
        nvme_path = f"{pcie}/{vmd}/pci10000:e1/{nvme}"
        for address, pci_class, ids, driver in (
            (vmd, "0x010400", ("0x8086", "0x467f"), "vmd"),
            (nvme, "0x010802", ("0x1344", "0x5407"), "nvme"),
            (hda, "0x040380", ("0x8086", "0x51c8"), "sof-audio-pci-intel-tgl"),
            (dsp, "0x048000", ("0x1022", "0x15e2"), "snd_pci_acp3x"),
            (ethernet, "0x020000", ("0x10ec", "0x8168"), "r8169"),
            (wifi, "0x028000", ("0x8086", "0x51f0"), "iwlwifi"),
        ):
            path = nvme_path if address == nvme else f"{pcie}/{address}"
            for key, value in (("class", pci_class), ("vendor", ids[0]), ("device", ids[1]),
                               ("subsystem_vendor", "0x1462"), ("subsystem_device", "0x13f1")):
                self.write(f"{path}/{key}", value)
            self.link(f"{path}/driver", f"bus/pci/drivers/{driver}")
            self.link(f"bus/pci/devices/{address}", path)

        codec = f"{pcie}/{hda}/ehdaudio0D0"
        for key, value in (("vendor_id", "0x10ec0256"), ("subsystem_id", "0x146213f1"),
                           ("revision_id", "0x100002"), ("chip_name", "ALC256")):
            self.write(f"{codec}/{key}", value)
        self.link("bus/hdaudio/devices/ehdaudio0D0", codec)
        self.link(f"{codec}/driver", "bus/hdaudio/drivers/snd_hda_codec_realtek")

        namespace = f"{nvme_path}/nvme/nvme0/nvme0n1"
        for key, value in (("nsid", 17), ("size", 8192), ("ro", 0),
                           ("queue/logical_block_size", 4096), ("queue/physical_block_size", 4096),
                           ("wwid", "SENSITIVE_WWID"), ("uuid", "SENSITIVE_UUID")):
            self.write(f"{namespace}/{key}", value)
        self.write(f"{nvme_path}/nvme/nvme0/serial", "SENSITIVE_SERIAL")
        self.write(f"{pcie}/{wifi}/net/wlan0/address", "SENSITIVE_MAC")
        self.link("block/nvme0n1", namespace)
        self.link("block/nvme0n1p1", namespace)

        report = collect(self.sysfs)
        pci = report["pci"]
        self.assertEqual([dev["address"] for dev in pci["audio"]], [hda, dsp])
        self.assertEqual(pci["raid_vmd"][0]["linux_driver"], "vmd")
        self.assertEqual(pci["nvme"][0]["address"], nvme)
        self.assertEqual(pci["ethernet"][0]["device"], "0x8168")
        self.assertEqual(pci["wifi_candidates"][0], {
            "address": wifi, "vendor": "0x8086", "device": "0x51f0",
            "subsystem_vendor": "0x1462", "subsystem_device": "0x13f1",
            "linux_driver": "iwlwifi", "class": "0x028000",
        })
        self.assertEqual(report["hda_codecs"], [{
            "linux_name": "ehdaudio0D0", "controller_address": hda, "vendor_id": "0x10ec0256",
            "subsystem_id": "0x146213f1", "revision_id": "0x100002", "chip_name": "ALC256",
            "linux_driver": "snd_hda_codec_realtek",
        }])
        self.assertEqual(report["nvme_namespaces"], [{
            "linux_name": "nvme0n1", "namespace_id": 17, "controller_address": nvme,
            "vmd_address": vmd, "logical_sector_bytes": 4096, "physical_sector_bytes": 4096,
            "capacity_bytes": 4194304, "linux_read_only": 0,
        }])
        self.assertNotIn("SENSITIVE", json.dumps(report))

    def test_i2c_hid_ancestry_acpi_ids_and_hid_identity(self):
        address = "0000:00:15.0"
        controller = f"devices/pci0000:00/{address}"
        platform_child = f"{controller}/i2c_designware.0"
        adapter = f"{platform_child}/i2c-5"
        other_controller = "devices/platform/AMDI0010:00"
        other_adapter = f"{other_controller}/i2c-6"
        client = f"{adapter}/i2c-ELAN1200:00"
        firmware = "bus/acpi/devices/ELAN1200:00"
        for key, value in (("class", "0x0c8000"), ("vendor", "0x8086"), ("device", "0x51e8")):
            self.write(f"{controller}/{key}", value)
        self.write("bus/pci/devices/0000:00:1e.0/class", "0x0c8000")
        self.link(f"bus/pci/devices/{address}", controller)
        self.link(f"{controller}/driver", "bus/pci/drivers/intel-lpss")
        self.link(f"{platform_child}/driver", "bus/platform/drivers/i2c_designware")
        self.link(f"{other_controller}/driver", "bus/platform/drivers/i2c_designware")
        self.link(f"{controller}/firmware_node", "bus/acpi/devices/INTC10CB:00")
        self.write("bus/acpi/devices/INTC10CB:00/path", "\\_SB_.PCI0.I2C0")
        self.write("bus/acpi/devices/INTC10CB:00/hid", "INTC10CB")

        for name, path in (("i2c-5", adapter), ("i2c-6", other_adapter)):
            self.write(f"{path}/name", "Synopsys DesignWare I2C adapter")
            self.link(f"bus/i2c/devices/{name}", path)
        self.link("bus/i2c/devices/i2c-ELAN1200:00", client)
        self.link(f"{client}/driver", "bus/i2c/drivers/i2c_hid_acpi")
        self.link(f"{client}/firmware_node", firmware)
        self.write(f"{firmware}/hid", "ELAN1200")
        self.write(f"{firmware}/path", "\\_SB_.PCI0.I2C0.TPD0")
        self.write(f"{firmware}/modalias", "acpi:ELAN1200:PNP0C50:")
        self.write(f"{firmware}/uid", "SENSITIVE_UID")
        self.write(f"{client}/0018:04F3:3128.0001/uevent", "HID_UNIQ=SENSITIVE_HID")

        self.write(f"{other_adapter}/6-002c/name", "HID mouse")
        self.link("bus/i2c/devices/6-002c", f"{other_adapter}/6-002c")
        self.link(f"{other_adapter}/6-002c/driver", "bus/i2c/drivers/i2c_hid")
        self.write(f"{adapter}/5-0050/name", "EEPROM")
        self.link("bus/i2c/devices/5-0050", f"{adapter}/5-0050")

        report = collect(self.sysfs)
        self.assertEqual([device["address"] for device in report["pci"]["i2c"]], [address])
        self.assertEqual(report["pci"]["i2c"][0]["linux_driver"], "intel-lpss")
        self.assertEqual(report["i2c_adapters"][0], {
            "linux_name": "i2c-5", "name": "Synopsys DesignWare I2C adapter",
            "controller_address": address, "controller_linux_driver": "i2c_designware",
            "acpi": {"path": "\\_SB_.PCI0.I2C0", "hid": "INTC10CB", "compatible_ids": []},
        })
        devices = report["i2c_hid_devices"]
        self.assertEqual([device["linux_name"] for device in devices], ["6-002c", "i2c-ELAN1200:00"])
        self.assertEqual(devices[0]["adapter"], "i2c-6")
        self.assertEqual(devices[0]["slave_address"], 0x2c)
        self.assertIsNone(devices[0]["controller_address"])
        self.assertEqual(devices[1], {
            "linux_name": "i2c-ELAN1200:00", "linux_driver": "i2c_hid_acpi", "adapter": "i2c-5",
            "controller_address": address, "slave_address": None,
            "acpi": {"path": "\\_SB_.PCI0.I2C0.TPD0", "hid": "ELAN1200", "compatible_ids": ["PNP0C50"]},
            "hid_ids": [{"vendor": "04f3", "product": "3128"}],
        })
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
