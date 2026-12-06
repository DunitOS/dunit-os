use alloc::{vec, vec::Vec};

use super::{controller::Controller, Error};

const NODE_LIMIT: usize = 128;
const WIDGET_TYPE: u32 = 0x0f << 20;
const DAC: u32 = 0 << 20;
const MIXER: u32 = 2 << 20;
const SELECTOR: u32 = 3 << 20;
const PIN: u32 = 4 << 20;
const DIGITAL: u32 = 1 << 9;
const HAS_POWER_CONTROL: u32 = 1 << 10;
const HAS_CONNECTION_LIST: u32 = 1 << 8;
const OUT_AMP: u32 = 1 << 2;
const IN_AMP: u32 = 1 << 1;
const AMP_OVERRIDE: u32 = 1 << 3;
const STEREO: u32 = 1;

const PIN_OUTPUT: u32 = 1 << 4;
const PIN_HEADPHONE: u32 = 1 << 3;
const PIN_PRESENCE: u32 = 1 << 2;
const PIN_EAPD: u32 = 1 << 16;

struct Widget {
    node: u8,
    caps: u32,
    connections: Vec<u8>,
}

struct Hop {
    node: u8,
    caps: u32,
    input: Option<u8>,
    connection_count: usize,
}

pub(super) struct Route {
    address: u8,
    group: u8,
    pub(super) codec_id: u32,
    hops: Vec<Hop>,
    pin_caps: u32,
    headphone: bool,
}

impl Route {
    pub(super) fn pin(&self) -> u8 {
        self.hops[0].node
    }

    pub(super) fn converter(&self) -> u8 {
        self.hops[self.hops.len() - 1].node
    }

    pub(super) fn configure(
        &self,
        controller: &mut Controller,
        stream_tag: u8,
        format: u16,
    ) -> Result<(), Error> {
        let address = self.address;
        for hop in self.hops.iter().rev() {
            if hop.caps & HAS_POWER_CONTROL != 0 {
                controller.power_up(address, hop.node)?;
            }
            if let Some(input) = hop.input {
                if hop.connection_count > 1 && hop.caps & WIDGET_TYPE != MIXER {
                    controller.verb(address, hop.node, short(0x701, input))?;
                }
                if hop.caps & IN_AMP != 0 {
                    let caps = amp_caps(controller, address, self.group, hop, 0x0d)?;
                    let gain = unity_gain(caps);
                    if hop.caps & WIDGET_TYPE == MIXER && caps & (1 << 31) != 0 {
                        for other in (0..hop.connection_count.min(16) as u8).filter(|&i| i != input)
                        {
                            set_amp(
                                controller,
                                address,
                                hop.node,
                                0x7000 | (u16::from(other) << 8) | 0x80,
                            )?;
                        }
                    }
                    if input < 16 {
                        set_amp(
                            controller,
                            address,
                            hop.node,
                            0x7000 | (u16::from(input) << 8) | gain,
                        )?;
                    }
                }
            }
            if hop.caps & OUT_AMP != 0 {
                let caps = amp_caps(controller, address, self.group, hop, 0x12)?;
                set_amp(controller, address, hop.node, 0xb000 | unity_gain(caps))?;
            }
        }
        let converter = self.converter();
        controller.verb(address, converter, long(2, format))?;
        controller.verb(address, converter, short(0x706, stream_tag << 4))?;
        let control = if self.headphone && self.pin_caps & PIN_HEADPHONE != 0 {
            0xc0
        } else {
            0x40
        };
        controller.verb(address, self.pin(), short(0x707, control))?;
        if self.pin_caps & PIN_EAPD != 0 {
            let current = controller.verb(address, self.pin(), short(0xf0c, 0))? as u8;
            controller.verb(address, self.pin(), short(0x70c, (current & 7) | 2))?;
        }
        Ok(())
    }
}

fn amp_caps(
    controller: &mut Controller,
    address: u8,
    group: u8,
    hop: &Hop,
    param: u8,
) -> Result<u32, Error> {
    let node = if hop.caps & AMP_OVERRIDE != 0 {
        hop.node
    } else {
        group
    };
    parameter(controller, address, node, param)
}

fn set_amp(controller: &mut Controller, address: u8, node: u8, value: u16) -> Result<(), Error> {
    controller.verb(address, node, long(3, value)).map(|_| ())
}

fn unity_gain(caps: u32) -> u16 {
    ((caps & 0x7f).min((caps >> 8) & 0x7f)) as u16
}

fn short(verb: u16, value: u8) -> u32 {
    (u32::from(verb) << 8) | u32::from(value)
}

fn long(verb: u8, value: u16) -> u32 {
    (u32::from(verb) << 16) | u32::from(value)
}

fn parameter(controller: &mut Controller, address: u8, node: u8, id: u8) -> Result<u32, Error> {
    controller.verb(address, node, short(0xf00, id))
}

fn children(value: u32) -> core::ops::Range<u8> {
    let first = ((value >> 16) as u8).min(NODE_LIMIT as u8);
    let end = first.saturating_add(value as u8).min(NODE_LIMIT as u8);
    first..end
}

fn connections(controller: &mut Controller, address: u8, node: u8) -> Result<Vec<u8>, Error> {
    let size = parameter(controller, address, node, 0x0e)?;
    let entries = (size & 0x7f) as u8;
    let width = if size & 0x80 != 0 { 16 } else { 8 };
    let stride = 32 / width;
    let mask = (1u32 << width) - 1;
    let range_bit = 1u32 << (width - 1);
    let mut result = Vec::new();
    for first in (0..entries).step_by(stride) {
        let packed = controller.verb(address, node, short(0xf02, first))?;
        for i in 0..stride.min(usize::from(entries - first)) {
            let value = (packed >> (i * width)) & mask;
            let end = value & !range_bit;
            let start = if value & range_bit != 0 {
                let Some(&previous) = result.last() else {
                    return Ok(Vec::new());
                };
                u32::from(previous) + 1
            } else {
                end
            };
            if start > end
                || end >= NODE_LIMIT as u32
                || result.len() + (end - start + 1) as usize > NODE_LIMIT
            {
                return Ok(Vec::new());
            }
            result.extend((start..=end).map(|id| id as u8));
        }
    }
    Ok(result)
}

fn route_to_converter(widgets: &[Widget], pin: u8) -> Option<Vec<Hop>> {
    let mut by_node = [None; NODE_LIMIT];
    for widget in widgets {
        by_node[usize::from(widget.node)] = Some(widget);
    }
    let mut queue = Vec::with_capacity(widgets.len());
    let mut end = 0;
    let mut predecessor = [None; NODE_LIMIT];
    predecessor[usize::from(pin)] = Some((pin, 0));
    queue.push(pin);
    while let Some(&node) = queue.get(end) {
        end += 1;
        let widget = by_node[usize::from(node)]?;
        let kind = widget.caps & WIDGET_TYPE;
        if widget.caps & DIGITAL != 0 {
            continue;
        }
        if kind == DAC && widget.caps & STEREO != 0 {
            let mut hops = vec![Hop {
                node,
                caps: widget.caps,
                input: None,
                connection_count: 0,
            }];
            let mut next = node;
            while next != pin {
                let (parent, input) = predecessor[usize::from(next)]?;
                let widget = by_node[usize::from(parent)]?;
                hops.push(Hop {
                    node: parent,
                    caps: widget.caps,
                    input: Some(input),
                    connection_count: widget.connections.len(),
                });
                next = parent;
            }
            hops.reverse();
            return Some(hops);
        }
        if node == pin || matches!(kind, MIXER | SELECTOR) {
            for (input, &target) in widget.connections.iter().enumerate() {
                let idx = usize::from(target);
                if by_node[idx].is_some() && predecessor[idx].is_none() {
                    predecessor[idx] = Some((node, input as u8));
                    queue.push(target);
                }
            }
        }
    }
    None
}

fn analog_output(
    controller: &mut Controller,
    address: u8,
    group: u8,
    codec_id: u32,
) -> Result<Option<Route>, Error> {
    // Some codecs will not enumerate their full topology until the function
    // group is powered. Node IDs and connection lists are both bounded by HDA.
    controller.power_up(address, group)?;
    let mut widgets = Vec::new();
    let mut pins = Vec::new();
    for node in children(parameter(controller, address, group, 4)?) {
        let caps = parameter(controller, address, node, 9)?;
        let kind = caps & WIDGET_TYPE;
        if caps & DIGITAL != 0 || !matches!(kind, DAC | PIN | MIXER | SELECTOR) {
            continue;
        }
        if kind == PIN {
            let pin_caps = parameter(controller, address, node, 0x0c)?;
            let config = controller.verb(address, node, short(0xf1c, 0))?;
            if pin_caps & PIN_OUTPUT == 0 || config >> 30 == 1 {
                continue;
            }
            let output_device = (config >> 20) & 0xf;
            let rank = match output_device {
                0 => 2, // line out
                1 => 1, // internal speaker
                2 if pin_caps & PIN_PRESENCE != 0 && config & (1 << 8) == 0 => {
                    if controller.verb(address, node, short(0xf09, 0))? & (1 << 31) == 0 {
                        continue;
                    }
                    0
                }
                2 => 3,
                _ => continue,
            };
            pins.push((rank, node, pin_caps, output_device == 2));
        }
        let connections = if caps & HAS_CONNECTION_LIST != 0 {
            connections(controller, address, node)?
        } else {
            Vec::new()
        };
        widgets.push(Widget {
            node,
            caps,
            connections,
        });
    }

    pins.sort_unstable_by_key(|&(rank, node, _, _)| (rank, node));
    for (_, node, pin_caps, headphone) in pins {
        if let Some(hops) = route_to_converter(&widgets, node) {
            return Ok(Some(Route {
                address,
                group,
                codec_id,
                hops,
                pin_caps,
                headphone,
            }));
        }
    }
    Ok(None)
}

pub(super) fn find_route(controller: &mut Controller, state: u16) -> Result<Route, Error> {
    for address in 0..15 {
        if state & (1 << address) == 0 {
            continue;
        }
        let codec_id = parameter(controller, address, 0, 0)?;
        if codec_id == 0 || codec_id == u32::MAX {
            continue;
        }
        for group in children(parameter(controller, address, 0, 4)?) {
            if parameter(controller, address, group, 5)? as u8 != 1 {
                continue;
            }
            if let Some(route) = analog_output(controller, address, group, codec_id)? {
                return Ok(route);
            }
        }
    }
    Err(Error::NoOutput)
}
