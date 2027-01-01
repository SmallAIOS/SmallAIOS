# Time in cars, aircraft and plants

Background for `design.md`. Nothing here is planned for the first phase, and nothing here claims conformance or certification. Looked up on 2027-01-01.

**How sure is a fact?** **[P]** read in a primary document (standard body, maker, source code). **[S]** secondary: an article, a maker's blog, a search extract of a document not opened. **[–]** no public figure found. Most of these standards are sold, not published, so figures marked [S] must be checked in the standard before anyone builds on them.

## The boards here

| | Orin NX in the J4012 | KR260 |
|---|---|---|
| Ethernet | One port, Realtek RTL8168H on PCIe | Four 1 Gb/s ports: Ethernet 0 and 1 on the processor side (GEM), 2 and 3 on the FPGA side; one SFP+ cage [P: UG1092] |
| Hardware timestamps | No sign of any: none in Linux's or Realtek's driver for this chip [P: source]; users report `none` [S: forum] | GEM has a timestamp unit that notes when PTP frames pass [P: UG1085, ch. 34]; Linux uses it and its pulse per second [P: source]. FPGA ports: with AMD's TSN block |
| Time-aware gates (802.1Qbv) | No | Not seen for GEM. AMD's example shows PTP, Qbv, Qbu, CB and Qci on the FPGA ports [P: AMD example]. The block is sold under its own licence [S] |
| GNSS pulse | A pin on the header may do; not looked into | AMD's example feeds a GPS receiver's pulse and its text output through the FPGA [P] |
| Battery clock | Chip and holder exist, no cell fitted (`design.md` D11) | The processor has one [P: UG1085]; whether the board can power it was not found |
| CAN, ARINC 429, MIL-STD-1553, IRIG-B | CAN exists in the SoC; the others need an added interface | Needs transceivers; logic can go into the FPGA |
| SmallAIOS runs there | Yes | **No.** `fpga-manager-v1` plans parts of a platform crate |

So "KR260: possible" below always means: after SmallAIOS has been brought up there, with an Ethernet driver. That is a large piece of work of its own.

## Profiles

| Profile | Accuracy asked for | Hardware needed | J4012 | KR260 | In our `bus` or `net` code today | Plan |
|---|---|---|---|---|---|---|
| **Common** | | | | | | |
| NTP (RFC 5905, 4330) | None fixed; RFC 4330 speaks of a few tens of ms [P]. On a quiet local network under Linux 5 to 100 µs were measured [S] | None | **Yes, after the Ethernet work** | Possible | Nothing | **This change** |
| PTP default profile (IEEE 1588) | None fixed by the profile, as far as found [–] | Timestamps in the port for less than about 1 µs | Software stamps only: no gain over NTP | Possible, ports 0 and 1 | Nothing | Phase D |
| **Automotive** | | | | | | |
| gPTP (IEEE 802.1AS) | Design goal: below 1 µs over 7 hops [S: IRIT paper] | Timestamps in every port on the path; switches that take part | **No** | Possible | Nothing | `tsn-integration-v1` |
| TSN profile for vehicles (IEEE 802.1DG-2025) | Has no time profile yet; an amendment (P802.1DGei) is in work [S] | as gPTP | No | Possible | Nothing | `tsn-integration-v1`, watch the amendment |
| AUTOSAR time over Ethernet | Points to 802.1AS [S]; time can be protected against forgery [P: RS TimeSync] | as gPTP | No | Possible | Nothing | After gPTP; not planned |
| AUTOSAR time over CAN | Reference clock within 2 µs; no overall figure found [P: SWS, 4.1]. Two frames, SYNC and FUP; domains 0 to 15 [S]. No protection against forgery on classic CAN [P] | CAN controller that stamps frames | Not without a CAN driver | Possible | CAN frames and the CANaerospace service number for node synchronisation, without any action behind it. No AUTOSAR time | Phase F |
| **Aviation** | | | | | | |
| AFDX (ARINC 664 part 7) | None: the end systems are deliberately not synchronised; safety of timing comes from limits on each virtual link [P: part 7 text]. How aircraft pass the date over it was not found [–] | – | – | – | Virtual links, gap control, redundancy. Times are passed in by the caller; no time message | Nothing to build. A date would be an ordinary message |
| ARINC 429 time words | Label 125: UTC in 0.1 minute steps. Label 150: UTC in 1 s steps. Label 260: date. Labels 140 and 141: fractions of a second [P: maker's interface document] | ARINC 429 receiver; for better than a word's travel time also the GNSS receiver's separate time mark | No | Possible with added hardware | Words, labels, BCD and BNR. Label 150 is packed as hours, minutes, seconds and is *not* plain BNR [S], so it needs its own decoder | Phase F |
| MIL-STD-1553 | None in the standard, as far as found. Common chips count in steps of 2 to 64 µs [S]. Mode code 17 carries 16 bits whose meaning the designer chooses [S] | 1553 terminal | No | Possible with added hardware | Mode codes 1 and 17 are decoded and built. Nothing uses the value as time | Phase F |
| IRIG-B (RCC 200-16) | DC signal: edges within 1 µs, jitter at most 200 ns [P: RCC 200-16]. Modulated on 1 kHz: tens of µs in practice [S] | Edge capture or a converter input | No | Possible: capture in the FPGA | Nothing | Not planned |
| Time-Triggered Ethernet (SAE AS6802) | Below 1 µs is claimed; no measurement of the standard's own hardware found [S]. Survives faulty nodes by averaging over several masters [S: NASA report] | Special switches and end systems | No | Only with bought or own logic | Nothing | **Not planned** |
| TSN profile for aerospace (IEEE 802.1DP-2025 / SAE AS6675) | No figure found [–]. Two kinds: asynchronous without common time, synchronous with gPTP [P: working group slides, draft stage] | as gPTP and gates; redundant paths | No | Possible with the TSN block | Nothing | `tsn-integration-v1`, later |
| SpaceWire time-codes (for completeness) | A 6-bit count, no date | SpaceWire port | No | Possible | **Done:** sending and checking of the count | Phase F, if used |
| **Industry** | | | | | | |
| TSN for automation (IEC/IEEE 60802:2026) | Working clock 1 µs over at least 64, if possible 100 devices [P: slides of 2022]; global time 100 µs [S] | as gPTP and gates | No | Possible with the TSN block | Nothing | `tsn-integration-v1` |
| Power profile (IEC/IEEE 61850-9-3) | 1 µs over up to 15 switches; 250 ns for the source, 50 ns per switch [S]. 250 + 15 × 50 = 1,000 ns (calculated). Source must bridge 5 s alone [S] | Timestamps in the port; switches that correct for their delay | No | Possible, ports 0 and 1 | Nothing | Phase D, on demand |
| Power profile (IEEE C37.238-2017) | Same limits, with added data on total error and local time [S] | same | No | Possible | Nothing | Phase D, on demand |
| PROFINET IRT | 1 µs jitter [S: PROFINET body's and Siemens' pages]. Own protocol (PTCP) | Special chip: software alone is too uneven [S] | No | Only with bought logic | Nothing | **Not planned** |
| EtherCAT distributed clocks | At most 1 µs; the clocks are compared entirely in hardware [P: EtherCAT Technology Group] | A device needs an EtherCAT chip or logic. A *main device* needs only a normal port | As main device thinkable; no stack | As device only with licensed logic | Nothing | **Not planned** |
| **All fields** | | | | | | |
| GNSS pulse per second | Depends on the receiver; not looked up [–] | One input with capture, plus a date from elsewhere | Not looked into | Shown by AMD | Nothing | Phase F |

## What these fields have in common

1. **A plant's working clock is not the date.** 802.1AS-2020 allows several domains with different time scales; IEC/IEEE 60802 uses one for the process and one for the date. Ours are separate objects (`design.md` D2).
2. **Two sources at once.** IEEE 802.1ASdm defines hot standby: two grandmasters in two domains, running at the same time. Its stations do not elect a master; the roles are set from outside [P: slides of 2022].
3. **Losing the source is normal.** The clock must go on and say how wrong it may be.
4. **A wrong source is worse than none.** Hence agreement, overlap with the own range, and a visible dispute.
5. **The port decides, not the protocol.** Below about 1 µs the timestamp must come from hardware.

## Sources

Read directly:

- NTP: [RFC 5905](https://www.rfc-editor.org/rfc/rfc5905) (in force), [RFC 4330](https://www.rfc-editor.org/rfc/rfc4330) (replaced by it; used for its advice to small clients), [RFC 8633](https://www.rfc-editor.org/rfc/rfc8633), [RFC 8915](https://www.rfc-editor.org/rfc/rfc8915), [RFC 9109](https://www.rfc-editor.org/rfc/rfc9109). Leap seconds: [IERS Bulletin C](https://datacenter.iers.org/data/latestVersion/bulletinC.txt)
- Linux v6.12, for facts only: [`r8169_main.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/realtek/r8169_main.c), [`macb_ptp.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/cadence/macb_ptp.c), [`igb_main.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/intel/igb/igb_main.c), [`igc_main.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/intel/igc/igc_main.c), [`ice_main.c`](https://github.com/torvalds/linux/blob/v6.12/drivers/net/ethernet/intel/ice/ice_main.c); from the current branch [`rtc-nvidia-vrs10.c`](https://github.com/torvalds/linux/blob/master/drivers/rtc/rtc-nvidia-vrs10.c) and [`tegra234-p3767.dtsi`](https://github.com/torvalds/linux/blob/master/arch/arm64/boot/dts/nvidia/tegra234-p3767.dtsi)
- Copies of Realtek's own drivers: [`r8168`](https://github.com/mtorromeo/r8168), [`r8125`](https://github.com/awesometic/realtek-r8125-dkms)
- NVIDIA's firmware: [`MaximRealTimeClockLib.c`](https://github.com/NVIDIA/edk2-nvidia/blob/main/Silicon/NVIDIA/Library/MaximRealTimeClockLib/MaximRealTimeClockLib.c)
- KR260: [user guide UG1092](https://ch.farnell.com/site/binaries/content/assets/common/product-family-documents/amd-kria-k24-k26/kria-kr260-robotics-starter-kit-user-guide.pdf), [PTP and GNSS example](https://xilinx.github.io/kria-apps-docs/kr260/build/html/docs/gps_1588_ptp/src/hw_arch_platform.html), [TSN example](https://xilinx.github.io/kria-apps-docs/kr260/ros2_multinode_communication_via_tsn/0_3/build/html/docs/hw_arch_platform.html), [processor manual UG1085](https://0x04.net/~mwk/xidocs/ug/ug1085-zynq-ultrascale-trm.pdf)
- J401: [data sheet](https://files.seeedstudio.com/wiki/reComputer-J4012/reComputer-J401-datasheet.pdf)
- 802.1: [webinar on synchronisation, 2022](https://ieee802.org/1/files/public/docs2022/webinar-garner-synchronization-0222.pdf), [aerospace profile overview, 2024](https://www.ieee802.org/1/files/public/docs2024/dp-jabbar-profile-overview-0924-v01.pdf), [IRIT paper on 802.1AS](https://www.irit.fr/~Katia.Jaffres/Fichiers/2021ETR.pdf)
- AUTOSAR R24-11: [time over CAN](https://www.autosar.org/fileadmin/standards/R24-11/CP/AUTOSAR_CP_SWS_TimeSyncOverCAN.pdf), [requirements](https://www.autosar.org/fileadmin/standards/R24-11/FO/AUTOSAR_FO_RS_TimeSync.pdf)
- ARINC 664 part 7, a copy held by a university; ARINC 429 time labels from a [GPS sensor maker's interface document](https://www.redimec.com.ar/contenido/productos/pdf/1425469572_1.pdf)
- [EtherCAT Technology Group](https://www.ethercat.org/en/technology.html)

Seen as search extracts only:

- NVIDIA forum on PTP: [Orin Nano](https://forums.developer.nvidia.com/t/ptp-hardware-clock-on-jetson-orin-nano/300330), [Orin NX](https://forums.developer.nvidia.com/t/ptp-ieee-1588-in-orin-nx/249367); on the battery clock: [thread](https://forums.developer.nvidia.com/t/how-to-maintain-system-clock-with-external-rtc/378969); [J4012 product page](https://www.seeedstudio.com/reComputer-J4012-p-5586.html)
- Software timestamps: [chrony examples](https://chrony-project.org/examples.html), [a 2023 test](https://quantum5.ca/2023/01/26/microsecond-accurate-time-synchronization-lan-with-ptp/), [PTPd](https://en.wikipedia.org/wiki/PTPd)
- [802.1 TSN project list](https://1.ieee802.org/tsn/), [IEC/IEEE 60802](https://1.ieee802.org/tsn/iec-ieee-60802/), [its limits in a 2026 paper](https://arxiv.org/pdf/2608.20500), [P802.1DGei](https://standards.ieee.org/ieee/802.1DGei/12769/)
- Power profiles: [Nokia manual](https://infocenter.nokia.com/public/7705SAR234R1A/topic/com.nokia.basic-system-guide/iec-ieee-61850-9-3-c37-238-2017.html), [Wikipedia](https://en.wikipedia.org/wiki/IEC/IEEE_61850-9-3)
- PROFINET: [PROFINET North America](https://us.profinet.com/profinet-irt-isochronous-real-time/), [Siemens ERTEC manual](https://docs.industrial-operations-x.siemens.cloud/r/en-us/v1.0/ertec-2100/ertec-2100/communication/irt-isochronous-real-time-communication)
- AS6802: [NASA/CR-2012-217554](https://ntrs.nasa.gov/api/citations/20120003666/downloads/20120003666.pdf), [NASA slides](https://ntrs.nasa.gov/api/citations/20170009923/downloads/20170009923.pdf)
- MIL-STD-1553: [Holt FAQ](https://www.holtic.com/mil-std-1553-faqs), [designer's notes](https://www.milstd1553.com/resources-2/desginers-guide/designers-notes/3-system-design/). IRIG: [RCC 200-16](https://www.trmc.osd.mil/wiki/download/attachments/113019842/200-16_IRIG_Serial_Time_Code_Formats.pdf), [Arbiter](https://www.arbiter.com/files/product-attachments/irig_accuracy_and_connection_requirements.pdf). Label 150: [Square Peg document](https://squarepeg.ca/wp-content/uploads/2021/08/DC210206v16-BPLT-ARINC-429-ICD.pdf)
- AMD's TSN block licence: [Mouser listing](https://www.mouser.com/ProductDetail/Xilinx/EF-DI-1GTSN-BRG-EPT-PROJ?qs=rrS6PyfT74cM3fGdjVEMxw%3D%3D). Intel i210: [TSN documentation for Linux](https://tsn.readthedocs.io/qdiscs.html)
