# 3D model per footprint

Written by `partCoverage.test.ts` (`npx vitest run src/viewer3d -u`).

## Built-in parts: 252

| Generator | Parts | Footprints |
|---|---|---|
| capacitor | 20 | C_0402, C_0603, C_0805, C_1206, C_1210, C_1812 |
| crystal | 5 | Crystal_SMD_2016-4Pin, Crystal_SMD_2520-4Pin, Crystal_SMD_3225-4Pin, Crystal_SMD_5032-4Pin, XTAL_32K768_3215 |
| crystal-can | 2 | Crystal_HC49-US_P4.88mm, XTAL_HC-49S_SMD |
| diode | 26 | D_SMA, D_SMB, D_SMC, D_SOD-123, D_SOD-323, D_SOD-523 |
| dip | 1 | DIP-4_W7.62mm |
| electrolytic | 10 | CP_Elec_10x10.2, CP_Elec_4x5.4, CP_Elec_5x5.4, CP_Elec_6.3x5.4, CP_Elec_6.3x7.7, CP_Elec_8x10.2, CP_SMD_D10x10mm, CP_SMD_D6.3x7.7mm, CP_SMD_D8x10mm |
| electrolytic-tht | 3 | CP_Radial_D10mm_P5mm, CP_Radial_D12.5mm_P5mm, CP_Radial_D8mm_P3.5mm |
| ferrite | 5 | BLM18AG601SN1_0603, BLM21PG221SN1_0805, FB_0402, FB_0603, FB_0805 |
| fuse-chip | 3 | F_1206, F_1812 |
| gullwing | 55 | HSOIC-8-1EP_3.9x4.9mm_P1.27mm_EP2.41x3.1mm, HSOIC-8-1EP_3.9x4.9mm_P1.27mm_EP2.4x3.1mm, HSOIC-8_3.9x4.9mm_P1.27mm_EP2.95x4.9mm, HVSSOP-8-1EP_3x3mm_P0.65mm_EP1.88x1.98mm, SOIC-16_7.5x10.26mm_P1.27mm, SOIC-8_3.9x4.9mm_P1.27mm, SOIC-8_5.3x5.3mm_P1.27mm, SOP-16_3.9x9.9mm_P1.27mm, SOT-223-3_TabPin2, SOT-23, SOT-23-5, SOT-23-6, TSOP-54_10.16x22.2mm_P0.8mm, TSOT-23-6, TSSOP-20_4.4x6.5mm_P0.65mm |
| header | 16 | PinHeader_1x02_P2.54mm, PinHeader_1x03_P2.54mm, PinHeader_1x04_P2.54mm, PinHeader_1x05_P2.54mm, PinHeader_1x06_P2.54mm, PinHeader_1x07_P2.54mm, PinHeader_1x08_P2.54mm, PinHeader_1x09_P2.54mm, PinHeader_1x10_P2.54mm, PinHeader_2x02_P2.54mm, PinHeader_2x03_P2.54mm, PinHeader_2x04_P2.54mm, PinHeader_2x05_P2.54mm, PinHeader_2x08_P2.54mm, PinHeader_2x10_P2.54mm, PinHeader_2x20_P2.54mm |
| header-smd | 1 | PinHeader_2x05_P1.27mm_SMD |
| inductor | 5 | L_0402, L_0603, L_0805, L_1206, L_1210 |
| jst | 3 | JST_PH_B2B-PH-K_1x02_P2.00mm_Vertical, JST_PH_B3B-PH-K_1x03_P2.00mm_Vertical, JST_PH_B4B-PH-K_1x04_P2.00mm_Vertical |
| led | 4 | LED_0402, LED_0603, LED_0805, LED_1206 |
| lug | 3 | Lug_M3, Lug_M4, Lug_M5 |
| module | 2 | ESP32-C3-MINI-1, ESP32-WROOM-32E |
| no-lead | 24 | LGA-14_2.5x3mm_P0.5mm_NoEP, LGA-16_3x3mm_P0.5mm_NoEP, QFN-24-1EP_4x4mm_P0.5mm_EP2.6x2.6mm, QFN-24-1EP_4x4mm_P0.5mm_EP2.7x2.7mm, QFN-32-1EP_5x5mm_P0.5mm, Sensirion_DFN-4_1.5x1.5mm_P0.8mm, TDSON-8_5x6mm, TSDSON-8_3.3x3.3mm, VQFN-16-1EP_3x3mm_P0.5mm_EP1.68x1.68mm, VQFN-16-1EP_3x3mm_P0.5mm_EP1.6x1.6mm, VQFN-24-1EP_4x4mm_P0.5mm_EP2.5x2.5mm, WQFN-14-1EP_2.5x2.5mm_P0.5mm_EP1.2x1.2mm, WQFN-24-1EP_4x4mm_P0.5mm_EP2.7x2.7mm, WQFN-32-1EP_5x5mm_P0.5mm_EP3.1x3.1mm, WSON-8-1EP_6x5mm_P1.27mm_EP3.4x4.3mm |
| no body (bare copper) | 13 | Fiducial_1mm_Mask2mm, MountingHole_M2.5_NPTH, MountingHole_M2.5_Pad, MountingHole_M2_NPTH, MountingHole_M2_Pad, MountingHole_M3_NPTH, MountingHole_M3_Pad, MountingHole_M4_NPTH, MountingHole_M4_Pad, PogoPads_1x04_P2.54mm, TestPoint_Pad_D1.0mm, TestPoint_Pad_D1.5mm, TestPoint_THTPad_D2.0mm_Drill1.0mm |
| power-inductor | 14 | L_10x10mm, L_12.5x12.5mm, L_4x4mm, L_5x5mm, L_7x7mm, L_SMD_10x10, L_SMD_3x3, L_SMD_4x4, L_SMD_5x5, L_SMD_6x6, L_SMD_8x8, L_SRP1038A, L_WE-LQS_5040, L_WE-PD_7345 |
| quad-gullwing | 1 | LQFP-48_7x7mm_P0.5mm |
| resistor | 7 | R_0402, R_0603, R_0805, R_1206, R_1210, R_2010, R_2512 |
| shunt | 2 | R_Shunt_1206_4T, R_Shunt_2512_4T |
| switch | 2 | SW_Tactile_6x6_SMD, SW_Tactile_6x6mm_THT |
| tab-tht | 2 | TO-220-3_Vertical |
| tabbed | 8 | LFPAK56, TO-252-2_DPAK, TO-263-2_D2PAK |
| tantalum | 6 | CP_EIA-3528, CP_EIA-7343, CP_Tantalum_A_3216-18, CP_Tantalum_B_3528-21, CP_Tantalum_C_6032-28, CP_Tantalum_D_7343-31 |
| terminal | 8 | TerminalBlock_1x02_P10.16mm, TerminalBlock_1x02_P7.62mm, TerminalBlock_1x03_P10.16mm, TerminalBlock_1x03_P7.62mm, TerminalBlock_1x04_P5.08mm, TerminalBlock_1x04_P7.62mm, TerminalBlock_Phoenix_MKDS-1,5-2-5.08, TerminalBlock_Phoenix_MKDS-1,5-3-5.08 |
| usb-c | 1 | USB_C_Receptacle_16P_TopMount |

## Generated package families (one example each): 83

| Generator | Parts | Footprints |
|---|---|---|
| bga | 2 | BGA-256_14x14mm_P0.8mm, WLCSP-25_2.1x2.1mm_P0.4mm |
| capacitor | 9 | CHIP_0201, CHIP_0402, CHIP_0603, CHIP_0805, CHIP_1206, CHIP_1210, CHIP_1812, CHIP_2010, CHIP_2512 |
| crystal | 5 | Crystal_SMD_2016-4Pin, Crystal_SMD_2520-4Pin, Crystal_SMD_3215-2Pin, Crystal_SMD_3225-4Pin, Crystal_SMD_5032-4Pin |
| diode | 6 | D_SMA, D_SMB, D_SMC, D_SOD-123, D_SOD-323, D_SOD-523 |
| dip | 2 | DIP-28_W15.24mm, DIP-8_W7.62mm |
| electrolytic | 1 | CP_SMD_D8x10mm |
| electrolytic-tht | 2 | CP_Radial_D16mm_P7.5mm, CP_Radial_D5mm_P2mm |
| gullwing | 15 | HTSSOP-16-1EP_4.4x5.2mm_P0.65mm_EP3x3mm, MSOP-10_3x3mm_P0.5mm, SOIC-16_7.5x10.26mm_P1.27mm, SOIC-8_3.9x4.9mm_P1.27mm, SOT-223, SOT-23, SOT-23-5, SOT-23-6, SOT-323_SC-70, SOT-353_SC-70-5, SOT-363_SC-70-6, SSOP-20_5.3x7.2mm_P0.65mm, TSOP-54_10.16x22.2mm_P0.8mm, TSSOP-14_4.4x4.55mm_P0.65mm, TSSOP-20_4.4x6.5mm_P0.65mm |
| header | 5 | PinHeader_1x04_P2.54mm, PinHeader_1x06_P1.27mm, PinHeader_2x05_P1.27mm, PinHeader_2x07_P2mm, PinHeader_2x20_P2.54mm |
| lga | 1 | LGA-16_2.2x2.2mm_P0.5mm |
| lug | 3 | Lug_M3, Lug_M4, Lug_M5 |
| no-lead | 5 | DFN-8-1EP_3x3mm_P0.65mm_EP1.6x2.4mm, QFN-32-1EP_5x5mm_P0.5mm_EP3.45x3.45mm, QFN-48-1EP_7x7mm_P0.5mm_EP5.6x5.6mm, TDSON-8_5x6mm, TSDSON-8_3.3x3.3mm |
| no body (bare copper) | 4 | Fiducial_1mm, MountingHole_M3, PogoPads_1x04_P2.54mm, TestPad_D1.5mm |
| power-inductor | 2 | L_12.5x12.5mm, L_5x5mm |
| quad-gullwing | 3 | LQFP-144_20x20mm_P0.5mm, LQFP-64_10x10mm_P0.5mm, TQFP-32_7x7mm_P0.8mm |
| shield | 1 | Shield_20x15mm |
| shunt | 2 | R_Shunt_1206_4T, R_Shunt_2512_4T |
| tab-tht | 3 | TO-220-2_Vertical, TO-220-3_Vertical, TO-247-3_Vertical |
| tabbed | 5 | LFPAK56, SOT-89-3, TO-252-2_DPAK, TO-263-2_D2PAK, TO-263-7_D2PAK |
| tantalum | 4 | CP_EIA-3216, CP_EIA-3528, CP_EIA-6032, CP_EIA-7343 |
| terminal | 3 | TerminalBlock_1x02_P10.16mm, TerminalBlock_1x02_P5.08mm, TerminalBlock_1x03_P3.5mm |

## Other packages, by hand-written example footprint: 58

| Generator | Parts | Footprints |
|---|---|---|
| audio | 1 | Jack_3.5mm_Audio_Horizontal |
| axial | 2 | D_DO-41_P10.16mm_Horizontal, R_Axial_DIN0207_L6.3mm_D2.5mm_P10.16mm_Horizontal |
| barrel | 1 | BarrelJack_Horizontal |
| battery | 1 | BatteryHolder_CR2032_SMD |
| bnc | 2 | BNC_Jack_Horizontal, BNC_Jack_Vertical |
| box-header | 2 | BoxHeader_2x07_P2.00mm_Vertical_JTAG, IDC-Header_2x05_P2.54mm_Vertical |
| buzzer | 1 | Buzzer_12x9.5mm_P7.6mm |
| choke | 1 | L_CommonMode_7x6mm_SMD |
| coax-mini | 1 | U.FL_Receptacle_Vertical |
| crystal | 1 | Oscillator_SMD_7.0x5.0mm-4Pin |
| dip-switch | 1 | SW_DIP_SPSTx04_W7.62mm_P2.54mm |
| disc | 1 | C_Disc_D5.0mm_W2.5mm_P5.00mm |
| encoder | 1 | RotaryEncoder_EC11E_Vertical |
| ffc | 1 | FFC_1x10-1MP_P0.5mm_Horizontal |
| film | 1 | C_Rect_L13.0mm_W5.0mm_P10.00mm_Film |
| fuse-tht | 2 | Fuse_Radial_L7.4mm_P5.1mm, Fuseholder_Clip_5x20mm_P22.6mm |
| generic | 1 | CustomPart_17 |
| hdmi | 1 | HDMI_A_Receptacle_Horizontal |
| header-angled | 2 | PinHeader_1x04_P2.54mm_Horizontal, PinHeader_2x05_P2.54mm_Horizontal |
| header-smd | 1 | PinHeader_2x05_P2.54mm_Vertical_SMD |
| heatsink | 1 | Heatsink_25x25mm_2Pins |
| jst | 1 | JST_XH_B3B-XH-A_1x03_P2.50mm_Vertical |
| jst-side | 2 | JST_PH_S4B-PH-K_1x04_P2.00mm_Horizontal, JST_SH_SM04B-SRSS-TB_1x04-1MP_P1.00mm_Horizontal |
| led-multi | 1 | LED_RGB_5050_5.0x5.0mm |
| led-tht | 2 | LED_D3.0mm, LED_D5.0mm |
| m2 | 1 | M.2_Key_M_Socket_H4.2mm |
| melf | 2 | D_MiniMELF, R_MiniMELF_MMA-0204 |
| power-inductor | 1 | L_Radial_D10.0mm_P5.00mm |
| relay | 1 | Relay_SPDT_SRD_19x15.5mm |
| rj45 | 1 | RJ45_8P8C_Shielded_Horizontal |
| sd | 1 | microSD_Card_Socket_Horizontal |
| slide-switch | 1 | SW_Slide_SPDT_8.5x3.7mm_THT |
| sma | 3 | SMA_Coaxial_Horizontal, SMA_Coaxial_Vertical, SMA_EdgeMount_Coaxial |
| socket | 2 | PinSocket_1x06_P2.54mm_Vertical, PinSocket_2x04_P2.54mm_Vertical |
| standoff | 1 | Standoff_M3_Pad |
| switch | 1 | SW_SPST_Tactile_6x6mm_SMD |
| tab-tht | 1 | TO-220-3_Horizontal_TabDown |
| terminal | 1 | TerminalBlock_Phoenix_MKDS-1,5-3-5.08_1x03_P5.08mm |
| testpoint | 1 | TestPoint_Loop_D1.8mm_Drill1.0mm |
| to-92 | 1 | TO-92_Inline |
| transformer | 1 | Transformer_EE16_THT |
| trimmer | 1 | Potentiometer_Trimmer_9.5x4.8mm_Vertical |
| usb-a | 1 | USB_A_Receptacle_Horizontal |
| usb-b | 1 | USB_B_Receptacle_Horizontal |
| usb-c | 1 | USB_C_Receptacle_24P_MidLength |
| usb-micro | 1 | USB_Micro-B_Receptacle_SMD |
| usb-mini | 1 | USB_Mini-B_Receptacle_SMD |
