use super::*;

fn request<'a>(p: &'a Project, block: &'a CircuitBlock, nets: &'a Nets) -> BlockRequest<'a> {
    BlockRequest {
        sheet_id: p.first_sheet_id().expect("a sheet"),
        block,
        net_bindings: nets,
        passive_size: None,
        position: None,
    }
}

type Nets = BTreeMap<String, String>;

fn plan_of(p: &Project, block: &CircuitBlock) -> Result<BlockPlan, BlockError> {
    plan(p, &request(p, block, &Nets::new    assert!(plan.warnings.iter().any(|w| w.contains("incomplete")));
()))
}

fn value(plan: &BlockPlan, name: &str) -> f64 {
    let v = plan.values.iter().find(|v| v.name == name);
    v.unwrap_or_else(|| panic!("no value {name}")).value
}

fn ldo(regulator: &str) -> LdoRegulator {
    LdoRegulator {
        regulator: regulator.into(),
        vin_v: 5.0,
        vout_v: 3.3,
        iout_a: 0.2,
        ..LdoRegulator::default()
    }
}

#[test]
fn the_catalogue_describes_every_block() {
    let examples = CircuitBlock::examples();
    assert_eq!(examples.len(), CATALOGUE.len());
    for (block, info) in examples.iter().zip(CATALOGUE) {
        assert_eq!(block.kind(), info.kind);
        assert_eq!(block.info().title, info.title);
        let names: BTreeSet<_> = info.params.iter().map(|x| x.name).collect();
        assert_eq!(names.len(), info.params.len(), "{}", info.kind);
    }
}

#[test]
fn examples_plan_on_an_empty_sheet() {
    let p = Project::new("t");
    for block in CircuitBlock::examples() {
        let plan = plan_of(&p, &block).unwrap_or_else(|e| panic!("{}: {e}", block.kind()));
        assert!(!plan.basis.is_empty(), "{} cites nothing", plan.kind);
        assert!(plan.values.iter().all(|v| v.value.is_finite()));
        let grid = |v: i64| v % 2_540_000 == 0;
        for part in &plan.parts {
            assert!(grid(part.position.x) && grid(part.position.y), "{part:?}");
        }
    }
}

#[test]
fn i2c_limits_follow_the_specification_formulas() {
    let p = Project::new("t");
    let mut q = I2cPullups {
        supply_v: 3.3,
        speed: I2cSpeed::Fast,
        bus_capacitance_f: 100e-12,
        pullup_ohm: None,
    };
    let plan = plan_of(&p, &CircuitBlock::I2cPullups(q.clone())).unwrap();
    assert!((value(&plan, "Rmin") - 966.67).abs() < 0.1);
    assert!((value(&plan, "Rmax") - 3540.7).abs() < 1.0);
    assert_eq!(plan.parts[0].value, "1.8k");
    // 10 kΩ is too weak for 100 pF in Fast-mode.
    q.pullup_ohm = Some(10e3);
    assert!(plan_of(&p, &CircuitBlock::I2cPullups(q.clone())).is_err());
    // Above the bus capacitance limit.
    q.pullup_ohm = None;
    q.bus_capacitance_f = 500e-12;
    assert!(plan_of(&p, &CircuitBlock::I2cPullups(q)).is_err());
}

#[test]
fn a_regulator_is_checked_against_its_ratings() {
    let p = Project::new("t");
    let ok = plan_of(&p, &CircuitBlock::LdoRegulator(ldo("LDO_SOT-23-5"))).unwrap();
    assert!((value(&ok, "dissipation") - 0.34).abs() < 1e-9);
    assert!(ok.warnings.iter().any(|w| w.contains("NOT checked")));
    let refused = |q: LdoRegulator| {
        let e = plan_of(&p, &CircuitBlock::LdoRegulator(q)).unwrap_err();
        assert!(matches!(e, BlockError::UnsupportedPart { .. }), "{e}");
    };
    refused(LdoRegulator {
        vin_v: 12.0,
        ..ldo("LDO_SOT-23-5")
    });
    refused(LdoRegulator {
        iout_a: 0.5,
        ..ldo("LDO_SOT-23-5")
    });
    refused(LdoRegulator {
        vin_min_v: Some(3.4),
        ..ldo("LDO_SOT-23-5")
    });
    refused(LdoRegulator {
        vout_v: 1.8,
        ..ldo("LDO_SOT-23-5")
    });
    // Only an absolute maximum (6.5 V) is known; the output is stated in the name.
    refused(LdoRegulator {
        vin_v: 12.0,
        ..ldo("AP2112K-3.3_SOT-23-5")
    });
    refused(LdoRegulator {
        vin_v: 6.0,
        vout_v: 5.0,
        ..ldo("ME6211C33_SOT-23-5")
    });
    refused(ldo("R_0603"));
    let old = plan_of(&p, &CircuitBlock::LdoRegulator(ldo("AMS1117-3.3_SOT-223"))).unwrap();
    assert!(old.warnings.iter().any(|w| w.contains("ESR")));
}

#[test]
fn a_hot_regulator_warns() {
    let mut p = Project::new("t");
    let mut def = builtin::get("LDO_SOT-23-5").unwrap();
    // The marker of a footprint the library could not complete (ADR-0078).
    def.provenance.push_str(" NEEDS-SLOT");
    for (name, value, unit) in [("theta_ja", 250.0, "°C/W"), ("tj_max", 125.0, "°C")] {
        def.ratings.push(eak_core::Rating {
            name: name.into(),
            value,
            unit: unit.into(),
            source: "test".into(),
            verified: false,
        });
    }
    p.library.insert(def.id.clone(), def);
    let mut q = ldo("LDO_SOT-23-5");
    q.iout_a = 0.3;
    // 25 + 0.51 W * 250 °C/W = 152.5 °C.
    let plan = plan_of(&p, &CircuitBlock::LdoRegulator(q)).unwrap();
    assert!((value(&plan, "junction temperature") - 152.5).abs() < 1e-6);
    assert!(plan.warnings.iter().any(|w| w.contains("junction limit")));
}

#[test]
fn capacitors_leave_half_their_voltage_rating() {
    let p = Project::new("t");
    let q = ResistorDivider {
        vin_v: 48.0,
        vout_v: 12.0,
        filter_f: Some(100e-9),
        ..ResistorDivider::default()
    };
    let plan = plan_of(&p, &CircuitBlock::ResistorDivider(q)).unwrap();
    // 12 V needs a 24 V rating: the 25 V 1206 part, not the 16 V 0603.
    let c = plan.parts.iter().find(|x| x.refdes == "C1").unwrap();
    assert_eq!(c.component_id, "C_1206");
}

#[test]
fn bad_requests_are_refused_with_the_reason() {
    let p = Project::new("t");
    let usb = CircuitBlock::UsbCSink(UsbCSink {
        receptacle: Some("NO_SUCH_PART".into()),
        ..UsbCSink::default()
    });
    let e = plan_of(&p, &usb).unwrap_err();
    assert_eq!(e.to_string(), "part NO_SUCH_PART not in library");
    let led = IndicatorLed {
        supply_v: 1.8,
        forward_v: 2.0,
        current_a: 0.005,
        ..IndicatorLed::default()
    };
    let e = plan_of(&p, &CircuitBlock::IndicatorLed(led)).unwrap_err();
    assert!(matches!(e, BlockError::Calc(_)), "{e}");

    let led = &CircuitBlock::examples()[4];
    let nets = Nets::from([("anode".to_string(), "X".to_string())]);
    let e = plan(&p, &request(&p, led, &nets)).unwrap_err();
    assert!(e.to_string().contains("no port"), "{e}");
    let nets = Nets::from([("vcc".to_string(), "GND".to_string())]);
    let e = plan(&p, &request(&p, led, &nets)).unwrap_err();
    assert!(e.to_string().contains("must differ"), "{e}");
}

#[test]
fn rails_are_named_from_their_voltage() {
    assert_eq!(rail_name(3.3), "3V3");
    assert_eq!(rail_name(5.0), "5V");
    assert_eq!(rail_name(12.0), "12V");
    assert_eq!(rail_name(1.25), "1V25");
}
