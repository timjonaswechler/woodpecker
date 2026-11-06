# L2: aufgezeichnete Evidenz — lokal abgenommen

Echte Signalstation auf Apple M1 Pro/Metal, macOS 27.2, 1440×900 physische Pixel,
Scale 1, tatsächliche Assets/UI/MSAA4/AcesFitted; nicht-pipelined und asynchrone
Pipelinekompilierung. [recorded.json](recorded.json) trennt Ausführung, Source-/
Programm-/Asset-/Profilfingerprints und bestätigte lokale Abnahme. Kein sauberer zukünftiger
Commitlauf wird behauptet: Ausgangs-HEAD war `18f0913`, der L2-Arbeitsbaum dirty.

## Ausgeführt

- **90/90 Headless-Einträge:** 63 Original-/Kontrollfälle, 14 interne Owner,
  13 L1-Fälle. Erwarteter Scope-Exit 2; keine Gesamt-/GitHubabnahme.
- Tatsächliche SDKgruppe Signature → Pending-Drop → History → Local-Provider
  auf einer Session, mit ownerbezogenem echtem Shutdown/Drop/Join. Alle vier
  Einzelläufe und der Pending-Drop-/History-Teilverbund zusätzlich bestanden.
  Zehn öffentliche Rustowner bleiben zehn; Sonderprofile teilen nicht diese Session.
- Vier eigenständige CLI-Beispiele einschließlich Unicode und frischem Replay;
  endgültige Dateien erst nach tatsächlichem Serverjoin gehasht.
- Reale logische Gerätefehler während Warp, pending Capture und Pause:
  primäres typisiertes `render_panicked`, keine Fehlbildpublikation, Pipes/
  Reader/Writer/Kind tatsächlich beendet und eigene Prozessgruppe verschwunden.
  Der erwartete App-Fehlerexit wird nicht zum erfolgreichen Prozess-Exit umgedeutet.
- Wiederverwendung in anderer Reihenfolge auf einem PID sowie negative queued-
  Input- und unowned-Command-Kontrollen. Die zusätzliche owned-input-Fixture
  führt ausdrücklich **null** Originalowner aus; ihr Erfolg ist die erwartete
  Ablehnung, kein grüner Ersatzfall.
- Direkte Messung: drei Warps à 600 Ticks auf einem App-PID, 120 ausgewiesene
  Warm-up-Ticks; F8/Pace/Max/Progress/Stop/Pause und echte Bilder bestanden.
  RenderFPS sind keine Monitorpresents. Kein nativer/headless Speedupvergleich.
- 131 Harnesschecks, 21 App-Units, beide Clippyprofile (`-D warnings`), Format/
  Diff, isolierter Headless- und rendererfreier Hostgraph; acht separate SDK-
  GPUfälle samt 3D-Licht-/Schattendifferenz bestanden.

Die letzte direkte Messung bewahrt **2715 Bevy-Time-Channelwarnungen** auf.
Die feste ManualDuration-Uhr und ihre Tick-/Zeit-/Pauseorakel bestehen unabhängig
vom Renderzeitkanal; siehe [Einordnung](../../../../docs/performance.md#headless-metal-direkt-messen).
Die Warnungen bleiben erhalten, nicht unterdrückt oder auf andere Clockprofile
verallgemeinert.

## Echte Bilder und frisches Replay

| Dateien | Aussage |
| --- | --- |
| [A initial](a-initial.png), [B initial](b-initial.png) | Gleiche tatsächliche Initialpixel, zwei frische Appprozesse. |
| [A final](a-final.png), [B final](b-final.png) | Aktion verändert RGBbild; Replay reproduziert gleiche Endpixel. |
| [Notes vorher](example-notes-before.png), [nachher](example-notes-after.png) | Eigenständiges Textbeispiel, bestehende echte UI und Unicodeeingabe. |
| [Performance](performance.png) | Tatsächliche Spielszene/Overlay aus dem direkten Messowner. |

Alle sieben PNGs sind RGB8/1440×900. Das vollständige aufgezeichnete JSONL mit
acht ursprünglichen Commands, drei Zustandscheckpoints, fünf Aktionsticks und
finalem Footer steht im Manifest. Captures laufen außerhalb der Recordingliste
und ändern weder SimulationTicks noch Default-/Virtual-/Fixed-/tatsächliche
Real-Snapshots. Quelldatei und Bilder wurden nach wirklichem Join erneut geprüft.

## Native Qualifikation und erhaltene Fehlversuche

**L2 lokal abgenommen, Abschlussreview APPROVE:** Nach ausdrücklicher Zusage
teilweiser Fenstersichtbarkeit bestand zuerst der unveränderte native Replay-
Einzelfall, danach der gesamte aktuelle native Umfang **99/99**, Exit 0 mit
Feature-Matrix. Alle zehn nativen Rustowner bestehen, einschließlich Snapshot
und Localprovider. Das ist ein eigener aktueller Nachweis, kein Ersetzen durch
historische L1-Evidenz. Verhaltensquellen/Budgets/Orakel blieben unverändert.

Die Implementationsnachprüfung ist **APPROVE**, zwei Sol-Runden in Pi/xhigh.
S1 erzwungenes Cleanup, S2 Dokumentpfade und S3 post-Join-Localprovider-Orakel sind
unabhängig bestätigt erledigt; keine offenen oder abgelehnten Codefindings,
Nutzung nicht verfügbar. Runde 3 bestätigt unabhängig die finale Evidenz und
L2-Abnahmereife, einschließlich aktueller nativer 99/99, Source-/Binärhashes und
unveränderter Verhaltensbytes nach Runde 2. Keine neuen Findings.

Nach der früher beobachteten Sperre fehlte die Sperrmarkierung bei einer späteren
rein lesenden Abfrage; der Hauptbildschirm war aktiv/wach. Unter der bestehenden
bedingten Freigabe folgte der ausdrücklich neue aktuelle Native-Lauf. Auch nach
seinem Fehler fehlte die Sperrmarkierung. Das misst nicht die gesamte Laufzeit
oder Fenster-Sichtbarkeit und belegt **keine alleinige Lock-Ursache**. Keine
Entsperr-/Fokus-/Displayänderung und keine automatische Ersatzapp. Nach gesonderter
Sichtbarkeitszusage fanden die zwei benannten qualifizierenden Läufe statt; keine
verdeckte Wiederholung im Owner. Die früheren **66/1/32**- und **80/1/18**-Fehlläufe
sowie der sekundäre Server-Cleanup-Exit 1 (`forced=false`) bleiben erhalten.
Userzugesagte Sichtbarkeit ist keine durchgehende OS-Messung; eine kausale
Softwarekorrektur der früheren Surfacefehler wird nicht behauptet.
Ausschließlich lokale L2-Commits, kein Push; CI pausiert; kein echter Provider;
L3–L5 unbegonnen.

Die 41 im Manifest einzeln genannten **committeten** historischen/L1-Evidenz-,
R05- und CI-Dateien sind gegenüber `18f0913` bytegleich. Das alte L1-Manifest
bleibt unverändert. Frühere ungetrackte `target/`-Studienarchive waren vor dem
ersten L2-Parentbuild nicht mehr vorhanden; keine neue Prüfung dieser fehlenden
Roharchive wird behauptet. Neue Rohbelege und Fehlversuche bleiben lokal unter den
relativen `raw_refs`; persönliche Absolutpfade/interne Threadkennungen sind hier
nicht enthalten. Vorbereitete große Binaries bleiben lokal, ihre Hashes im Manifest.

## Gezielte Reviewregressionen

Der technische Fatal-Peer bleibt nach Fatal bis SIGKILL lebendig. Der echte
Faultowner muss ihn trotz erhaltener primärer Renderdiagnose wegen erzwungenem
Cleanup ablehnen. Ein natürlich gejointer Peer mit Exit 0 oder 1 wird separat
akzeptiert; `physical_complete` und `forced` sind unabhängig vom Prozess-Exit.
Alle drei realen GPUfehlerphasen wurden danach erneut mit unforced Join bestanden.

Die zusätzliche Localprovider-I/O-Probe erzeugt **erst nach echtem SDK Drop/Join**
eine eigene unerwartete Datei. Ohne finales Orakel blieb der Originalowner fälschlich
grün (Exit 0); mit der Korrektur scheitern sowohl Single als auch Vierergruppe
mit Exit 101 am exakten `post-join outside file set`. Positive Single-/Gruppenläufe
prüfen nun finale Report-/Archivmengen, reguläre Bytes, Symlinkziel und Sentinel.
Keine zusätzliche öffentliche Rust-Test-ID und keine synthetische Session.

Die Carrier [provider_join_probe.rs](provider_join_probe.rs) und
[build_provider_probe.py](build_provider_probe.py) bewahren die ausführbaren
Probenbytes ohne persönliche Pfade. Sie sind **ausdrückliche Fehlerproben**, keine
Standarddiscovery und keine zusätzliche Produktabnahme. Nur mit neuer passender
Headless-GPU-/eigener-I/O-Freigabe, vorbereitetem `APP` und dem `SDK_CONFIG`
(`sdk-headless.toml`) eines tatsächlichen L2-SDK-Laufs:

```sh
# Vom Repo-Root, Carrier in ihr benanntes Ausführungsverzeichnis kopieren.
mkdir -p target/headless-l2-proof
cp tests/headless/evidence/l2/provider_join_probe.rs target/headless-l2-proof/
cp tests/headless/evidence/l2/build_provider_probe.py target/headless-l2-proof/
CARGO_NET_OFFLINE=true cargo test --offline --locked --no-default-features \
  --features cli,client,offscreen,screenshot,server,ui --test contracts --no-run \
  --message-format=json > target/headless-l2-proof/116-provider-probe-deps.jsonl
python3 target/headless-l2-proof/build_provider_probe.py
WOODPECKER_TEST_RENDERED=1 WOODPECKER_TEST_HEADLESS=1 \
WOODPECKER_TEST_APP="$APP" WOODPECKER_TEST_APP_CONFIG="$SDK_CONFIG" \
CARGO_NET_OFFLINE=true target/headless-l2-proof/provider-join-probe \
  --exact local_provider::local_provider_contract --nocapture --test-threads=1
# Erwartet Exit 101 UND die genannte Post-Join-Assertion; anderer Abbruch ist kein Nachweis.
```

Die aufgezeichnete Gruppenvariante verwendet dieselben vier Originalfunktionen
und den expliziten SDKgruppenvertrag; ihr erwarteter Fehler wird nicht als
bestandener Produktowner gezählt. Rohlogs `118` (Bug), `119`/`120` (detektierte
Single-/Gruppenkontamination) bleiben lokal erhalten.

## Prüfen und wiederholen

CPU-Audit benötigt vorhandenes Pillow, aber keine Builds, App, GPU oder Netzwerk:

```sh
python3 -B -m tests.headless.audit_l2
```

Er prüft aktuelle Sourcebytes, eingefrorene Dateien, PNGs, Replay und aufgezeichnete
Scope-/Joinbedingungen. `new_gpu_execution:false` beschreibt nur den Audit.
`l2_acceptance_complete:true` gilt ausschließlich für das abgenommene L2-Profil,
nicht für den gesamten R05-/L3–L5-Umfang oder externe Veröffentlichung.

Neue tatsächliche Ausführung nur mit passender erneuter Freigabe und frischen
Outputpfaden: [L2-Anleitung](../../../README.md#l2-persistenz-und-lokale-einstiegspunkte),
[Originalowner-/Profilmatrix](../../../../docs/headless-plan/L2.md),
[Direktmessung](../../../../docs/performance.md#headless-metal-direkt-messen).
