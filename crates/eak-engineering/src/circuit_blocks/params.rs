//! Typed parameters of the circuit blocks and the catalogue that describes them. The tool input
//! schema and `describe_circuit_block` are both generated from [`CATALOGUE`]; a test holds it to
//! the serde shape of the types.

use super::NetKind;
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

/// One circuit block with its parameters. Quantities are SI base units (V, A, Ω, F, Hz, s, °C).
/// An omitted optional parameter takes the default the catalogue states; an unknown one is
/// refused.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum CircuitBlock {
    UsbCSink(UsbCSink),
    LdoRegulator(LdoRegulator),
    McuMinimum(McuMinimum),
    I2cPullups(I2cPullups),
    IndicatorLed(IndicatorLed),
    Crystal(Crystal),
    ResetButton(ResetButton),
    ResistorDivider(ResistorDivider),
    BuckConverter(BuckConverter),
    InputProtection(InputProtection),
    HalfBridge(HalfBridge),
    CurrentSense(CurrentSense),
    LowSideSwitch(LowSideSwitch),
    OptoInput(OptoInput),
    Rs485Port(Rs485Port),
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct UsbCSink {
    #[serde(default)]
    pub receptacle: Option<String>,
    #[serde(default)]
    pub current_a: Option<f64>,
    #[serde(default)]
    pub vbus_capacitance_f: Option<f64>,
    #[serde(default)]
    pub usb2_data: Option<bool>,
    #[serde(default)]
    pub esd: Option<bool>,
    #[serde(default)]
    pub esd_part: Option<String>,
    #[serde(default)]
    pub shield: Option<ShieldTie>,
    #[serde(default)]
    pub pd_controller: Option<bool>,
    #[serde(default)]
    pub vbus_max_v: Option<f64>,
}

/// How the connector shield meets circuit ground.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ShieldTie {
    #[default]
    Direct,
    /// 1 MΩ in parallel with 4.7 nF.
    Rc,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LdoRegulator {
    pub regulator: String,
    pub vin_v: f64,
    pub vout_v: f64,
    pub iout_a: f64,
    #[serde(default)]
    pub vin_min_v: Option<f64>,
    #[serde(default)]
    pub input_capacitance_f: Option<f64>,
    #[serde(default)]
    pub output_capacitance_f: Option<f64>,
    #[serde(default)]
    pub output_esr_ohm: Option<f64>,
    #[serde(default)]
    pub enable_pullup: Option<bool>,
    #[serde(default)]
    pub ambient_c: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct McuMinimum {
    pub mcu: String,
    pub supply_v: f64,
    #[serde(default)]
    pub decoupling_f: Option<f64>,
    #[serde(default)]
    pub bulk_f: Option<f64>,
    #[serde(default)]
    pub reset_pin: Option<String>,
    #[serde(default)]
    pub reset_pullup_ohm: Option<f64>,
    #[serde(default)]
    pub reset_capacitance_f: Option<f64>,
    #[serde(default)]
    pub straps: Vec<Strap>,
    #[serde(default)]
    pub header: Vec<String>,
    #[serde(default)]
    pub pin_nets: BTreeMap<String, String>,
    #[serde(default)]
    pub unused_pins: Option<UnusedPins>,
}

/// A boot or strapping resistor on one MCU pin.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Strap {
    /// Pin number or name.
    pub pin: String,
    pub level: StrapLevel,
    #[serde(default)]
    pub ohm: Option<f64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum StrapLevel {
    High,
    Low,
}

/// What happens to MCU pins the block connects to nothing.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum UnusedPins {
    /// Left open for later wiring: ERC-001 reports each until it is used.
    #[default]
    Leave,
    /// Marked no-connect.
    NoConnect,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct I2cPullups {
    pub supply_v: f64,
    pub speed: I2cSpeed,
    pub bus_capacitance_f: f64,
    #[serde(default)]
    pub pullup_ohm: Option<f64>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum I2cSpeed {
    /// 100 kHz.
    #[default]
    Standard,
    /// 400 kHz.
    Fast,
    /// 1 MHz.
    FastPlus,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct IndicatorLed {
    pub supply_v: f64,
    pub forward_v: f64,
    pub current_a: f64,
    #[serde(default)]
    pub drive: Option<LedDrive>,
    #[serde(default)]
    pub led: Option<String>,
    #[serde(default)]
    pub color: Option<String>,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LedDrive {
    /// Supply to ground.
    #[default]
    AlwaysOn,
    /// Signal net to ground: lit when the signal is high.
    ActiveHigh,
    /// Supply to signal net: lit when the signal is low.
    ActiveLow,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Crystal {
    pub frequency_hz: f64,
    #[serde(default)]
    pub load_capacitance_f: Option<f64>,
    #[serde(default)]
    pub stray_capacitance_f: Option<f64>,
    #[serde(default)]
    pub crystal: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetButton {
    pub supply_v: f64,
    #[serde(default)]
    pub pullup_ohm: Option<f64>,
    #[serde(default)]
    pub debounce_s: Option<f64>,
    #[serde(default)]
    pub switch_only: Option<bool>,
    #[serde(default)]
    pub switch: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResistorDivider {
    pub vin_v: f64,
    pub vout_v: f64,
    #[serde(default)]
    pub bottom_ohm: Option<f64>,
    #[serde(default)]
    pub tolerance_pct: Option<f64>,
    #[serde(default)]
    pub filter_f: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuckConverter {
    pub converter: String,
    pub vin_v: f64,
    pub vout_v: f64,
    pub iout_a: f64,
    #[serde(default)]
    pub switching_frequency_hz: Option<f64>,
    #[serde(default)]
    pub feedback_v: Option<f64>,
    #[serde(default)]
    pub ripple_ratio: Option<f64>,
    #[serde(default)]
    pub inductance_h: Option<f64>,
    #[serde(default)]
    pub inductor: Option<String>,
    #[serde(default)]
    pub input_capacitance_f: Option<f64>,
    #[serde(default)]
    pub output_capacitance_f: Option<f64>,
    #[serde(default)]
    pub enable_pullup: Option<bool>,
    #[serde(default)]
    pub efficiency: Option<f64>,
    #[serde(default)]
    pub ambient_c: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InputProtection {
    pub vin_v: f64,
    pub current_a: f64,
    #[serde(default)]
    pub fuse: Option<bool>,
    #[serde(default)]
    pub fuse_part: Option<String>,
    #[serde(default)]
    pub tvs: Option<bool>,
    #[serde(default)]
    pub reverse: Option<bool>,
    #[serde(default)]
    pub mosfet: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HalfBridge {
    pub bus_v: f64,
    pub current_a: f64,
    #[serde(default)]
    pub drive_v: Option<f64>,
    #[serde(default)]
    pub driver: Option<String>,
    #[serde(default)]
    pub mosfet: Option<String>,
    #[serde(default)]
    pub gate_ohm: Option<f64>,
    #[serde(default)]
    pub gate_charge_c: Option<f64>,
    #[serde(default)]
    pub low_side_shunt: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CurrentSense {
    pub current_a: f64,
    pub supply_v: f64,
    #[serde(default)]
    pub gain: Option<f64>,
    #[serde(default)]
    pub amplifier: Option<String>,
    #[serde(default)]
    pub shunt: Option<String>,
    #[serde(default)]
    pub shunt_ohm: Option<f64>,
    #[serde(default)]
    pub bidirectional: Option<bool>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LowSideSwitch {
    pub load_v: f64,
    pub current_a: f64,
    pub drive_v: f64,
    #[serde(default)]
    pub inductive: Option<bool>,
    #[serde(default)]
    pub mosfet: Option<String>,
    #[serde(default)]
    pub gate_ohm: Option<f64>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OptoInput {
    pub input_v: f64,
    pub supply_v: f64,
    #[serde(default)]
    pub current_a: Option<f64>,
    #[serde(default)]
    pub forward_v: Option<f64>,
    #[serde(default)]
    pub pullup_ohm: Option<f64>,
    #[serde(default)]
    pub optocoupler: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rs485Port {
    pub supply_v: f64,
    #[serde(default)]
    pub transceiver: Option<String>,
    #[serde(default)]
    pub terminate: Option<bool>,
    #[serde(default)]
    pub bias: Option<bool>,
}

impl CircuitBlock {
    /// The serde tag, which is the id the catalogue lists.
    pub fn kind(&self) -> &'static str {
        match self {
            CircuitBlock::UsbCSink(_) => "usb_c_sink",
            CircuitBlock::LdoRegulator(_) => "ldo_regulator",
            CircuitBlock::McuMinimum(_) => "mcu_minimum",
            CircuitBlock::I2cPullups(_) => "i2c_pullups",
            CircuitBlock::IndicatorLed(_) => "indicator_led",
            CircuitBlock::Crystal(_) => "crystal",
            CircuitBlock::ResetButton(_) => "reset_button",
            CircuitBlock::ResistorDivider(_) => "resistor_divider",
            CircuitBlock::BuckConverter(_) => "buck_converter",
            CircuitBlock::InputProtection(_) => "input_protection",
            CircuitBlock::HalfBridge(_) => "half_bridge",
            CircuitBlock::CurrentSense(_) => "current_sense",
            CircuitBlock::LowSideSwitch(_) => "low_side_switch",
            CircuitBlock::OptoInput(_) => "opto_input",
            CircuitBlock::Rs485Port(_) => "rs485_port",
        }
    }

    pub fn info(&self) -> &'static BlockInfo {
        info(self.kind()).expect("every block kind is in the catalogue")
    }

    /// A working example of every block, in catalogue order.
    pub fn examples() -> Vec<CircuitBlock> {
        vec![
            CircuitBlock::UsbCSink(UsbCSink::default()),
            CircuitBlock::LdoRegulator(LdoRegulator {
                regulator: "LDO_SOT-23-5".into(),
                vin_v: 5.0,
                vout_v: 3.3,
                iout_a: 0.15,
                ..LdoRegulator::default()
            }),
            CircuitBlock::McuMinimum(McuMinimum {
                mcu: "ESP32-C3-MINI-1".into(),
                supply_v: 3.3,
                straps: ["IO2", "IO8", "IO9"]
                    .map(|pin| Strap {
                        pin: pin.into(),
                        level: StrapLevel::High,
                        ohm: None,
                    })
                    .to_vec(),
                header: ["VDD", "GND", "TXD0", "RXD0", "RESET", "IO9"]
                    .map(String::from)
                    .to_vec(),
                ..McuMinimum::default()
            }),
            CircuitBlock::I2cPullups(I2cPullups {
                supply_v: 3.3,
                speed: I2cSpeed::Fast,
                bus_capacitance_f: 100e-12,
                pullup_ohm: None,
            }),
            CircuitBlock::IndicatorLed(IndicatorLed {
                supply_v: 3.3,
                forward_v: 2.0,
                current_a: 0.005,
                ..IndicatorLed::default()
            }),
            CircuitBlock::Crystal(Crystal {
                frequency_hz: 16e6,
                load_capacitance_f: Some(12e-12),
                stray_capacitance_f: Some(3e-12),
                crystal: None,
            }),
            CircuitBlock::ResetButton(ResetButton {
                supply_v: 3.3,
                ..ResetButton::default()
            }),
            CircuitBlock::ResistorDivider(ResistorDivider {
                vin_v: 12.0,
                vout_v: 3.0,
                ..ResistorDivider::default()
            }),
            CircuitBlock::BuckConverter(BuckConverter {
                converter: "LMR33630_HSOIC-8".into(),
                vin_v: 24.0,
                vout_v: 5.0,
                iout_a: 2.0,
                ..BuckConverter::default()
            }),
            CircuitBlock::InputProtection(InputProtection {
                vin_v: 24.0,
                current_a: 3.0,
                ..InputProtection::default()
            }),
            CircuitBlock::HalfBridge(HalfBridge {
                bus_v: 24.0,
                current_a: 15.0,
                ..HalfBridge::default()
            }),
            CircuitBlock::CurrentSense(CurrentSense {
                current_a: 10.0,
                supply_v: 3.3,
                ..CurrentSense::default()
            }),
            CircuitBlock::LowSideSwitch(LowSideSwitch {
                load_v: 24.0,
                current_a: 1.0,
                drive_v: 5.0,
                ..LowSideSwitch::default()
            }),
            CircuitBlock::OptoInput(OptoInput {
                input_v: 24.0,
                supply_v: 3.3,
                ..OptoInput::default()
            }),
            CircuitBlock::Rs485Port(Rs485Port {
                supply_v: 3.3,
                ..Rs485Port::default()
            }),
        ]
    }
}

/// JSON shape of a parameter.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum ParamType {
    Number,
    Boolean,
    Text,
    Choice(&'static [&'static str]),
    /// List of strings.
    TextList,
    /// List of `{pin, level: high|low, ohm?}`.
    Straps,
    /// Object: pin number or name -> net name.
    PinNets,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct ParamInfo {
    pub name: &'static str,
    #[serde(rename = "type")]
    pub ty: ParamType,
    pub unit: &'static str,
    pub required: bool,
    /// Meaning, with the default of an optional parameter.
    pub description: &'static str,
}

/// A net of the block the caller may name through `net_bindings`.
#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct PortInfo {
    pub name: &'static str,
    /// Net used without a binding. Empty: a supply is named from its voltage (`3V3`, `5V`), a
    /// signal `<main part>_<PORT>`, unique to the instance.
    pub default_net: &'static str,
    pub kind: NetKind,
    pub description: &'static str,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize)]
pub struct BlockInfo {
    pub kind: &'static str,
    pub title: &'static str,
    pub summary: &'static str,
    pub params: &'static [ParamInfo],
    pub ports: &'static [PortInfo],
    /// Library parts the block uses besides R/C chip parts.
    pub parts: &'static str,
}

const fn req(name: &'static str, unit: &'static str, description: &'static str) -> ParamInfo {
    ParamInfo {
        name,
        ty: ParamType::Number,
        unit,
        required: true,
        description,
    }
}

const fn num(name: &'static str, unit: &'static str, description: &'static str) -> ParamInfo {
    opt(name, ParamType::Number, unit, description)
}

const fn opt(
    name: &'static str,
    ty: ParamType,
    unit: &'static str,
    description: &'static str,
) -> ParamInfo {
    ParamInfo {
        name,
        ty,
        unit,
        required: false,
        description,
    }
}

const fn part(name: &'static str, description: &'static str) -> ParamInfo {
    ParamInfo {
        name,
        ty: ParamType::Text,
        unit: "",
        required: true,
        description,
    }
}

const fn port(
    name: &'static str,
    default_net: &'static str,
    kind: NetKind,
    description: &'static str,
) -> PortInfo {
    PortInfo {
        name,
        default_net,
        kind,
        description,
    }
}

const GND: PortInfo = port("gnd", "GND", NetKind::Ground, "circuit ground");

pub const CATALOGUE: &[BlockInfo] = &[
    BlockInfo {
        kind: "usb_c_sink",
        title: "USB-C power sink",
        summary: "USB Type-C receptacle as a 5 V sink: separate 5.1 kΩ Rd on CC1 and CC2, VBUS capacitor, shield tie, USB 2.0 pairs joined on both sides with an optional ESD array.",
        params: &[
            opt("receptacle", ParamType::Text, "", "library id of the receptacle; default: the first library part with VBUS, GND, CC1 and CC2 pins"),
            num("current_a", "A", "current the design draws from VBUS; default 0.5, at most 3 (above 0.5 the design must read the CC voltage)"),
            num("vbus_capacitance_f", "F", "capacitor directly on VBUS, 1 µF to 10 µF; default 4.7 µF"),
            opt("usb2_data", ParamType::Boolean, "", "connect D+ and D-; default true (false marks them no-connect)"),
            opt("esd", ParamType::Boolean, "", "ESD array on D+ and D-; default: same as usb2_data"),
            opt("esd_part", ParamType::Text, "", "library id of a 2-line ESD array; default: the first library part with IO1, IO2, GND and VBUS pins"),
            opt("shield", ParamType::Choice(&["direct", "rc"]), "", "shield to ground: direct (default) or rc = 1 MΩ in parallel with 4.7 nF"),
            opt("pd_controller", ParamType::Boolean, "", "true: a USB PD controller with its own Rd terminates CC1 and CC2, so no 5.1 kΩ resistors are drawn, the nets USB_CC1 and USB_CC2 are ports, and up to 5 A is allowed; default false"),
            num("vbus_max_v", "V", "with pd_controller: the highest voltage it may negotiate; default 20 V"),
        ],
        ports: &[
            port("vbus", "VBUS", NetKind::Supply, "5 V from the cable"),
            GND,
            port("cc1", "USB_CC1", NetKind::Signal, "CC1, a port only with pd_controller"),
            port("cc2", "USB_CC2", NetKind::Signal, "CC2, a port only with pd_controller"),
            port("dp", "USB_DP", NetKind::Signal, "USB 2.0 D+"),
            port("dm", "USB_DM", NetKind::Signal, "USB 2.0 D-"),
        ],
        parts: "USB-C receptacle (pins VBUS, GND, CC1, CC2, optionally D+/D-, SBU, SHIELD); ESD array (IO1, IO2, GND, VBUS) when esd is on",
    },
    BlockInfo {
        kind: "ldo_regulator",
        title: "LDO regulator",
        summary: "Fixed-output linear regulator with input and output capacitors, optional output series resistance for stability, enable pull-up, and dissipation check.",
        params: &[
            part("regulator", "library id of a fixed-output regulator, e.g. LDO_SOT-23-5"),
            req("vin_v", "V", "highest input voltage"),
            req("vout_v", "V", "output voltage; must match the part's fixed output when its value states one"),
            req("iout_a", "A", "highest output current"),
            num("vin_min_v", "V", "lowest input voltage, for the dropout check; default vin_v"),
            num("input_capacitance_f", "F", "input capacitor; default 10 µF, or twice the part's stated minimum"),
            num("output_capacitance_f", "F", "output capacitor; default 10 µF (22 µF for 1117-class parts), or twice the part's stated minimum"),
            num("output_esr_ohm", "Ω", "resistor in series with the output capacitor, for parts that need ESR; default: the part's stated minimum ESR, else none"),
            opt("enable_pullup", ParamType::Boolean, "", "100 kΩ from EN to the input when the part has EN; default true"),
            num("ambient_c", "°C", "ambient for the junction estimate; default: the project's declared ambient, else 25"),
        ],
        ports: &[
            port("vin", "", NetKind::Supply, "regulator input"),
            port("vout", "", NetKind::Supply, "regulator output"),
            GND,
            port("en", "", NetKind::Signal, "enable, when the part has the pin"),
        ],
        parts: "the named regulator (pins VIN, VOUT, GND, optional EN)",
    },
    BlockInfo {
        kind: "mcu_minimum",
        title: "MCU minimum system",
        summary: "Microcontroller with one decoupling capacitor per supply pin, one bulk capacitor, reset pull-up and capacitor, strapping resistors and a programming header.",
        params: &[
            part("mcu", "library id of the MCU or module"),
            req("supply_v", "V", "supply voltage, checked against the part's ratings"),
            num("decoupling_f", "F", "capacitor per supply pin; default 100 nF"),
            num("bulk_f", "F", "bulk capacitor; default 10 µF"),
            opt("reset_pin", ParamType::Text, "", "reset or enable pin, number or name; default: the pin named EN, NRST, RESET, RST, RUN, MCLR or CHIP_PU"),
            num("reset_pullup_ohm", "Ω", "reset pull-up; default 10 kΩ"),
            num("reset_capacitance_f", "F", "reset capacitor to ground; default 100 nF (1 µF for ESP32 parts)"),
            opt("straps", ParamType::Straps, "", "boot/strapping resistors: pin, level high or low, ohm (default 10 kΩ); none by default"),
            opt("header", ParamType::TextList, "", "programming header, pin 1 first: VDD, GND, RESET or an MCU pin; 2 to 10 entries; none by default"),
            opt("pin_nets", ParamType::PinNets, "", "nets for other MCU pins, e.g. {\"IO4\": \"SDA\"}"),
            opt("unused_pins", ParamType::Choice(&["leave", "no_connect"]), "", "leave (default): open pins stay for later wiring and ERC-001 reports them; no_connect: mark them unused"),
        ],
        ports: &[
            port("vdd", "", NetKind::Supply, "MCU supply"),
            GND,
            port("reset", "", NetKind::Signal, "reset / enable; its net is NRST, or <MCU>_NRST when the design already has an NRST: bind it to join that one"),
        ],
        parts: "the named MCU; CONN_1xNN_P2.54 when header is given",
    },
    BlockInfo {
        kind: "i2c_pullups",
        title: "I2C bus pull-ups",
        summary: "One pair of pull-ups for a whole I2C bus, sized between the sink-current and rise-time limits. Refused when the bus already has pull-ups.",
        params: &[
            req("supply_v", "V", "bus pull-up voltage"),
            ParamInfo {
                name: "speed",
                ty: ParamType::Choice(&["standard", "fast", "fast_plus"]),
                unit: "",
                required: true,
                description: "bus mode: 100 kHz, 400 kHz or 1 MHz",
            },
            req("bus_capacitance_f", "F", "total capacitance of one line: pins, tracks and cable"),
            num("pullup_ohm", "Ω", "use this value instead; refused outside the computed limits"),
        ],
        ports: &[
            port("vcc", "", NetKind::Supply, "bus pull-up supply"),
            port("sda", "SDA", NetKind::Signal, "serial data"),
            port("scl", "SCL", NetKind::Signal, "serial clock"),
        ],
        parts: "none",
    },
    BlockInfo {
        kind: "indicator_led",
        title: "Indicator LED",
        summary: "LED with a series resistor computed from supply, forward voltage and current.",
        params: &[
            req("supply_v", "V", "voltage across resistor and LED when lit"),
            req("forward_v", "V", "LED forward voltage at current_a"),
            req("current_a", "A", "largest LED current wanted"),
            opt("drive", ParamType::Choice(&["always_on", "active_high", "active_low"]), "", "always_on (default): supply to ground; active_high: signal to ground; active_low: supply to signal"),
            opt("led", ParamType::Text, "", "library id of the LED; default LED_0603"),
            opt("color", ParamType::Text, "", "value text of the LED, e.g. Red"),
        ],
        ports: &[
            port("vcc", "", NetKind::Supply, "LED supply (always_on, active_low)"),
            GND,
            port("signal", "", NetKind::Signal, "driving signal (active_high, active_low)"),
        ],
        parts: "LED_0603 or the named LED (pins A and K)",
    },
    BlockInfo {
        kind: "crystal",
        title: "Crystal with load capacitors",
        summary: "Parallel-resonant crystal with two equal load capacitors computed from its load capacitance and the stray capacitance.",
        params: &[
            req("frequency_hz", "Hz", "crystal frequency, written as the part value"),
            num("load_capacitance_f", "F", "crystal load capacitance CL; default: the part's load_capacitance rating"),
            num("stray_capacitance_f", "F", "stray capacitance seen by the crystal, pins and tracks; default 3 pF (an assumption)"),
            opt("crystal", ParamType::Text, "", "library id of the crystal; default XTAL_3225"),
        ],
        ports: &[
            port("xin", "", NetKind::Signal, "oscillator input"),
            port("xout", "", NetKind::Signal, "oscillator output"),
            GND,
        ],
        parts: "XTAL_3225 or the named crystal",
    },
    BlockInfo {
        kind: "reset_button",
        title: "Reset button",
        summary: "Push button to ground with pull-up and debounce capacitor. switch_only adds just the button to a net that already has them.",
        params: &[
            req("supply_v", "V", "pull-up voltage"),
            num("pullup_ohm", "Ω", "pull-up; default 10 kΩ"),
            num("debounce_s", "s", "wanted RC time constant; default 1 ms"),
            opt("switch_only", ParamType::Boolean, "", "place only the switch; default false"),
            opt("switch", ParamType::Text, "", "library id of the switch; default SW_Tactile_6x6_THT"),
        ],
        ports: &[
            port("vcc", "", NetKind::Supply, "pull-up supply (not used with switch_only)"),
            GND,
            port("out", "", NetKind::Signal, "button net, low while pressed; bind it to the MCU's reset net, e.g. NRST"),
        ],
        parts: "SW_Tactile_6x6_THT or the named switch",
    },
    BlockInfo {
        kind: "resistor_divider",
        title: "Resistor divider",
        summary: "Unloaded two-resistor divider in 1 % values, with the worst-case output and an optional filter capacitor.",
        params: &[
            req("vin_v", "V", "input voltage"),
            req("vout_v", "V", "wanted output voltage"),
            num("bottom_ohm", "Ω", "bottom resistor; default 10 kΩ"),
            num("tolerance_pct", "%", "resistor tolerance for the worst case; default 1"),
            num("filter_f", "F", "capacitor from the output to ground; none by default"),
        ],
        ports: &[
            port("vin", "", NetKind::Supply, "divider input"),
            port("out", "", NetKind::Signal, "divider output"),
            GND,
        ],
        parts: "none",
    },
    BlockInfo {
        kind: "buck_converter",
        title: "Buck converter",
        summary: "Synchronous step-down converter with inductor (saturation above the converter's current limit), input, output, bootstrap and internal-supply capacitors, feedback divider, enable pull-up and loss estimate.",
        params: &[
            part("converter", "library id of a synchronous, internally compensated buck converter: LMR33630_HSOIC-8 (36 V 3 A), TPS563200_SOT-23-6 (17 V 3 A), AP63203_TSOT-26 (32 V 2 A, fixed 3.3 V)"),
            req("vin_v", "V", "highest input voltage"),
            req("vout_v", "V", "output voltage"),
            req("iout_a", "A", "highest output current"),
            num("switching_frequency_hz", "Hz", "from the datasheet; default: the part's switching_frequency rating"),
            num("feedback_v", "V", "reference at the FB pin, from the datasheet; default: the part's feedback_voltage rating"),
            num("ripple_ratio", "", "inductor ripple as a share of the output current; default 0.3"),
            num("inductance_h", "H", "default: computed from the ripple"),
            opt("inductor", ParamType::Text, "", "library id of the inductor; default: the smallest one with enough saturation current"),
            num("input_capacitance_f", "F", "input capacitor beside a 100 nF bypass; default 10 µF"),
            num("output_capacitance_f", "F", "total output capacitance, drawn as 22 µF parts; default: computed"),
            opt("enable_pullup", ParamType::Boolean, "", "100 kΩ from EN to the input; default true"),
            num("efficiency", "", "for the loss estimate, 0 to 1; default 0.88"),
            num("ambient_c", "°C", "ambient for the junction estimate; default: the project's declared ambient, else 25"),
        ],
        ports: &[
            port("vin", "", NetKind::Supply, "converter input"),
            port("vout", "", NetKind::Supply, "converter output"),
            GND,
            port("en", "", NetKind::Signal, "enable, when the part has the pin"),
        ],
        parts: "the named converter (pins VIN, GND, SW, FB, optional BOOT, EN, VCC, PG) and a power inductor",
    },
    BlockInfo {
        kind: "input_protection",
        title: "Supply input protection",
        summary: "Fuse, TVS and P-channel MOSFET against reverse polarity, with gate resistor and gate clamp, between a supply connector and the board's rail.",
        params: &[
            req("vin_v", "V", "highest normal input voltage"),
            req("current_a", "A", "highest input current"),
            opt("fuse", ParamType::Boolean, "", "default true"),
            opt("fuse_part", ParamType::Text, "", "library id of the fuse; default F_1206"),
            opt("tvs", ParamType::Boolean, "", "surge clamp behind the fuse; default true"),
            opt("reverse", ParamType::Boolean, "", "P-channel MOSFET against reverse polarity; default true"),
            opt("mosfet", ParamType::Text, "", "library id of the P-channel MOSFET; default: the smallest one that carries voltage and current"),
        ],
        ports: &[
            port("vin", "VIN_RAW", NetKind::Supply, "from the supply connector"),
            port("vout", "", NetKind::Supply, "protected rail"),
            GND,
        ],
        parts: "fuse, TVS, P-channel MOSFET, zener diode",
    },
    BlockInfo {
        kind: "half_bridge",
        title: "Half bridge",
        summary: "Two N-channel MOSFETs with a bootstrapped gate driver, gate resistors and pull-downs, bootstrap diode and capacitor, driver supply and bus capacitors. Three of them make a three-phase stage.",
        params: &[
            req("bus_v", "V", "highest bus voltage"),
            req("current_a", "A", "highest continuous phase current"),
            num("drive_v", "V", "gate drive supply; default 12"),
            opt("driver", ParamType::Text, "", "library id of a high and low side driver; default LM5109B_SOIC-8"),
            opt("mosfet", ParamType::Text, "", "library id of the N-channel MOSFET; default: the smallest one that carries voltage and current"),
            num("gate_ohm", "Ω", "gate resistor; default 10"),
            num("gate_charge_c", "C", "total gate charge of the MOSFET; default 100 nC"),
            opt("low_side_shunt", ParamType::Boolean, "", "true: the low-side source is the port low_source, for a current_sense block; default false (to ground)"),
        ],
        ports: &[
            port("vbus", "", NetKind::Supply, "power bus"),
            port("vdrive", "", NetKind::Supply, "gate drive supply"),
            GND,
            port("phase", "", NetKind::Signal, "switched output"),
            port("in_high", "", NetKind::Signal, "high-side input of the driver"),
            port("in_low", "", NetKind::Signal, "low-side input of the driver"),
            port("low_source", "", NetKind::Signal, "low-side source, a port only with low_side_shunt"),
        ],
        parts: "gate driver (pins VDD, HI, LI, VSS, LO, HS, HO, HB), two N-channel MOSFETs, bootstrap diode",
    },
    BlockInfo {
        kind: "current_sense",
        title: "Current sensing",
        summary: "Shunt with separate sense terminals and a current-sense amplifier, sized for the output swing and the shunt's power.",
        params: &[
            req("current_a", "A", "highest current to measure"),
            req("supply_v", "V", "amplifier supply, the full scale of the output"),
            num("gain", "V/V", "gain of the amplifier version; default 20"),
            opt("amplifier", ParamType::Text, "", "library id; default INA240A1_SOIC-8"),
            opt("shunt", ParamType::Text, "", "library id of the shunt; default: the smallest four-terminal land with twice the dissipation"),
            num("shunt_ohm", "Ω", "default: the largest stock value the output swing allows"),
            opt("bidirectional", ParamType::Boolean, "", "zero current at half the supply (parts with REF1 and REF2); default false"),
        ],
        ports: &[
            port("in", "", NetKind::Signal, "current enters the shunt"),
            port("out", "", NetKind::Signal, "current leaves the shunt"),
            port("signal", "", NetKind::Signal, "amplifier output"),
            port("vs", "", NetKind::Supply, "amplifier supply"),
            GND,
        ],
        parts: "current-sense amplifier (pins IN+, IN-, OUT, VS, GND, optional REF) and a shunt",
    },
    BlockInfo {
        kind: "low_side_switch",
        title: "Low-side load switch",
        summary: "N-channel MOSFET that switches a relay, solenoid, motor, fan or LED strip to ground, with gate resistor, gate pull-down and flyback diode.",
        params: &[
            req("load_v", "V", "highest load supply voltage"),
            req("current_a", "A", "highest load current"),
            req("drive_v", "V", "high level of the signal at the gate, e.g. 3.3 from an MCU"),
            opt("inductive", ParamType::Boolean, "", "flyback diode across the load; default true. false only for a purely resistive load on short wires"),
            opt("mosfet", ParamType::Text, "", "library id of the N-channel MOSFET; default: the smallest one that carries voltage and current"),
            num("gate_ohm", "Ω", "gate resistor; default 100"),
        ],
        ports: &[
            port("in", "", NetKind::Signal, "gate signal, high switches the load on"),
            port("load", "", NetKind::Signal, "low end of the load"),
            port("vload", "", NetKind::Supply, "load supply, the diode's other end; a port only with inductive"),
            GND,
        ],
        parts: "N-channel MOSFET, diode",
    },
    BlockInfo {
        kind: "opto_input",
        title: "Isolated digital input",
        summary: "Optocoupler input for 12 V or 24 V signals: series resistor sized for current and power, reverse-voltage diode and output pull-up. Low while energised.",
        params: &[
            req("input_v", "V", "nominal input voltage when on"),
            req("supply_v", "V", "logic supply of the output"),
            num("current_a", "A", "LED current; default 5 mA"),
            num("forward_v", "V", "LED forward voltage; default 1.2"),
            num("pullup_ohm", "Ω", "output pull-up; default 10 kΩ"),
            opt("optocoupler", ParamType::Text, "", "library id; default PC817_DIP-4"),
        ],
        ports: &[
            port("in_pos", "", NetKind::Signal, "input, positive wire"),
            port("in_neg", "", NetKind::Signal, "input return, not the board's ground"),
            port("vcc", "", NetKind::Supply, "logic supply"),
            GND,
            port("out", "", NetKind::Signal, "logic output, low while the input is on"),
        ],
        parts: "optocoupler (pins A, K, C, E), 1N4148W_SOD-123",
    },
    BlockInfo {
        kind: "rs485_port",
        title: "RS-485 port",
        summary: "Half-duplex transceiver with bypass, 120 Ω termination, defined receive state while the controller resets, and optional bus bias.",
        params: &[
            req("supply_v", "V", "transceiver supply; compare it with the part's datasheet"),
            opt("transceiver", ParamType::Text, "", "library id of a half-duplex transceiver; default LTC2850_SOIC-8, a 3.3 V part"),
            opt("terminate", ParamType::Boolean, "", "120 Ω across the bus; default true, false for a node that is not at an end"),
            opt("bias", ParamType::Boolean, "", "resistors that hold an idle bus at 0.2 V; default false, one node of a bus only"),
        ],
        ports: &[
            port("a", "", NetKind::Signal, "bus line A"),
            port("b", "", NetKind::Signal, "bus line B"),
            port("txd", "", NetKind::Signal, "data to send"),
            port("rxd", "", NetKind::Signal, "received data"),
            port("transmit", "", NetKind::Signal, "high: send, low: receive (DE and /RE joined)"),
            port("vcc", "", NetKind::Supply, "transceiver supply"),
            GND,
        ],
        parts: "RS-485 transceiver (pins RO, /RE, DE, DI, A, B, VCC, GND)",
    },
];

pub fn info(kind: &str) -> Option<&'static BlockInfo> {
    CATALOGUE.iter().find(|b| b.kind == kind)
}
