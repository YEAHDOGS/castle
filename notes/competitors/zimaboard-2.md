# Competitor note: IceWhale ZimaBoard 2 + ZimaOS

Filed 2026-12-01 (research note — no code). Source: a product video flagged by the founder on 2026-12-01, plus the maker's store page and independent reviews (Neowin, Yanko Design, gardinerbryant.com, pcnmobile). Mirrored in Wordsmith (castle project) the same day.

## What it is

ZimaBoard 2 is a single-board home server / personal cloud appliance from **IceWhale Technology** (Shanghai, founded ~2020 — the team behind CasaOS, 2021). It competes in Castle's exact category: a box in your home that replaces rented cloud services.

Timeline: Kickstarter April 22, 2025 → shipped to backers August 2025 → retail late 2025 / Q1 2026. IceWhale has shipped this category since the original ZimaBoard (2021) — this is an incumbent competitor, not a Castle clone.

## Hardware

| | |
|---|---|
| CPU | Intel N150, 4 cores, up to 3.6 GHz, 10W TDP |
| RAM | 8GB (model 832) or 16GB (1664) LPDDR5, soldered |
| Boot storage | 32GB / 64GB eMMC |
| Drives | 2× SATA 3.0 with power (drives not included); optional 2-bay aluminum drive frame |
| Network | 2× 2.5GbE |
| Expansion | 1× PCIe 3.0 x4, 2× USB 3.1, Mini-DisplayPort 1.4 |
| Chassis | Fanless finned aluminum, 140×83×31mm, 407g |

## Price

- 832: **$279** · 1664: **$349** (official store, Feb 2026 pricing notice; some reviews list $339/$399 MSRP; Amazon listings ~$386–436; Starter Kit with the drive frame ~$535–549). Drives cost extra.

## Software — ZimaOS

Evolved from CasaOS. Web dashboard with Files, Backup, a VM manager (ZVM), and an app store of **800+ one-click Docker apps** (Plex, Jellyfin, Immich, Home Assistant, Pi-hole, Crafty for Minecraft servers). The Zima client app auto-backs up phone photos and gives remote access from anywhere. Local account — no email or phone required. Local-AI angle: an accelerator in the PCIe slot runs Frigate for on-box person/car/pet recognition, no cloud.

Marketing pitch — Castle's pitch, in their words: "You don't need to pay for iCloud", "Zero Subscription Fees", "No monthly fees".

## What the flagged video shows

Saw-through-a-phone cold open under the iCloud caption; the finned board and 2-bay frame assembled; a full photo library (66,747 items) backing up with a live counter; the same photos then deleted from iCloud; working from a café over 5G; an upload race where the ZimaBoard finishes and Google Drive fails; the ZimaOS dashboard detecting 2× 4TB drives; the app store; Minecraft running on the box.

## Where Castle still differs

- **Hardware requirement:** ZimaBoard is an appliance you buy ($279+ before drives). Castle runs on hardware the household already owns.
- **Depth vs breadth:** ZimaOS hosts other people's apps. It has no equivalent of Castle's copy-on-write cloned desktops in ~30 seconds, no version-everything promise (files *and* game saves with rollback), no first-party local AI assistant, and no tamper-evident security record.
- **Their moat is real:** shipping hardware, strong industrial design, an 800-app store, retail distribution (Amazon + own store), and a worldwide audience built over years of CasaOS.

## Takeaway

The category is validated at retail using the exact anti-subscription pitch. The market education is being paid for by IceWhale. Castle's wedge stays differentiation — the whole computer, versioning, local AI, on hardware you already own — not NAS features. Worth reviewing before Castle hardware/packaging decisions.
