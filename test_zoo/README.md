# Modell-Zoo

Eigenständige Bevy-App zum Prüfen der 13 Objektmodelle aus [Signalstation](../test_app/README.md). `test_zoo` ist ein eigenes Workspace-Paket neben `test_app`; Objektdefinitionen, Modellaufbau und Assets kommen aus dessen Library. Es werden keine Modelle kopiert und keine Spielsysteme installiert.

## Starten

Vom Repository-Root. Native Fensterläufe benötigen einen entsperrten Mac und
wenigstens teilweise sichtbare eigene Fenster; diese Voraussetzung ist für einen
späteren Prüflauf frisch zuzusichern. L4.2 hat keine nativen Fensterläufe ausgeführt.

```sh
cargo run -p test_zoo
```

Alternativ funktioniert `cargo run --manifest-path test_zoo/Cargo.toml`. Die Assets werden unabhängig vom Arbeitsverzeichnis aus `test_app/asset/` geladen. Für Modell-Dateien gilt der gemeinsame [Asset-Standard von `test_app`](../test_app/README.md#asset-formate): glTF mit externen BIN-Dateien und gemeinsam genutzten PNG-Texturen. Die Objektmodelle des Zoos werden weiterhin direkt im gemeinsamen Rust-Code aufgebaut.

## Steuerung

| Eingabe | Aktion |
| --- | --- |
| Pfeil links / rechts | Modell auswählen |
| O | Alle Modelle nebeneinander zeigen |
| Linke Maustaste im Orbit-Bereich ziehen | Um das Modell drehen |
| Mausrad über einer Ansicht | Diese Ansicht zoomen |
| Klick auf Ansichtstitel / F1–F4 | Oben / Front / Rechts / Orbit einzeln anzeigen; erneut drücken für vier Ansichten |
| „Vier Ansichten“ / F5 | Alle vier Detailansichten zeigen |
| 1 / 2 / 3 | Gesperrt / bereit / benutzt beziehungsweise abgeholt |
| R | Ansicht zurücksetzen |
| Esc | Zoo schließen |

Die Detailansicht zeigt vier durch eine horizontale und eine vertikale Linie getrennte Kamerabereiche: **Oben** und **Front** in der oberen Reihe, **Rechts** und **Orbit** darunter. Oben, Front und Rechts blicken fest entlang der Modellachsen. Im Orbit-Bereich lässt sich die Kamera horizontal und vertikal vollständig um das Modell drehen, auch unter das Modell und über beide Pole hinweg. Jede Ansicht hat ihren eigenen Zoom; beim Umschalten zur Einzelansicht bleiben Zoom und Orbit-Ausrichtung erhalten. Die Gesamtübersicht mit O zeigt alle Modelle in einer gemeinsamen Orbit-Ansicht.

Der Boden ist ein transparenter Schattenfänger: Beleuchtete Bereiche sind unsichtbar, nur der von den Modellen geworfene Schatten wird als halbtransparente Abdunklung dargestellt. Material und eingebetteter Shader liegen unter `src/ground.rs` und `src/ground/shadow_catcher.wesl`.

Gezeigt werden Auftragstafel, Montagepresse, Lagerhebel, Ventil, Archivscanner, Generatorbedienung, Sendeschalter, Checkpoint, Belohnungstruhe und vier Ablagevarianten. Die Zustandsvorschau verändert keinen Spielstand.

Der gemeinsame Modellaufbau liegt in `test_app/src/level/objects/`, aufgeteilt nach Bedienobjekten. Der Zoo wählt über `ModelKind` ein Modell, baut es mit `spawn_model` auf und setzt dessen Vorschau über `VisualState`. Er benötigt keinen `Mission`-Zustand. Geometrie und Zustandsdarstellung bleiben dieselben wie im Spiel.

## Bildexport und aktueller Prüfstand

**L4.4 ist angehalten/unvollständig:** Der neue native Referenzvorflug endete
nach30s ohne bestätigte Surface-/Fenstersichtbarkeitsquittung. Ein echtes Window
wurde erstellt, tatsächliche Teilsichtbarkeit blieb ungeklärt. Keine Referenz-PNGs,
Masken, numerischen Grenzen oder ORACLE_LOCK; keine Kandidatenbewertung. Der
provisorische `zoo_native_reference`-Einstieg ist kein fertiger Referenzowner.
Nicht ohne neue Klärung/Zuteilung wiederholen; kein Fokus-/Unlockversuch.
Caffeinate wurde für den einzelnen begrenzten Vorflug nicht benötigt/verwendet.
Details und fehlende L4.4-Pflichten stehen in [L4 §14.1](../docs/headless-plan/L4.md#141-l44-angehalten--nativevorflug-ohne-sichtbarkeitsquittung).


**L4.3-C2:** Der Zoo-eigene Shot-/Readback-/PNGowner ist angeschlossen. Die
unabhängige C1-Prüfung schloss F01/F03, ließ F02/F04 teilweise offen. C2 bindet
jetzt alle benötigten View-/Phase-/Batch-/GPUgrafikpipelineversionen und prüft
reales zweites PBR-Pending, CompileError und die ursprüngliche Frist.
Die neue unabhängige C2-Prüfung steht aus. Keine L4-Paketabnahme, 67er-Ausführung,
numerische Bildqualifikation oder ORACLE_LOCK-Freigabe daraus ableiten.

| Auswahl vor Plugins | Pfad |
| --- | --- |
| Ohne Selektor oder `--zoo-native-viewer` | Originaler nativer Viewer, Defaultfeature `native` |
| `--zoo-capture ROOT` | Nativer Imageexport mit verborgenem Window; derselbe Shot-/Dateiowner, kein Headlessbeweis |
| `--zoo-headless-export ROOT` | Echte fensterlose Ausführung, separat ohne Defaultfeatures gebaut |

Die normale Export-CLI wählt ausschließlich den kanonischen67-Plan:
13 Modelle × front/back/side/used/locked plus zwei Übersichten. Die Detailshots
bleiben Orbit3+UI4; die vier nativen Detailviewports werden nicht in diese Bilder
eingefügt. Barlowfont, Caption, Previewzustände, PBR, MSAA4, AcesFitted und
transparenter Schattenfänger bleiben erhalten. Die originalen LDR-Kameras führen
AcesFitted im PBRshader aus; kein zusätzliches HDRprofil wurde eingeführt.

**Frischer Root:** Expliziter absoluter normalisierter Pfad unter vorhandenem
Elternordner, Blatt darf nicht existieren. Auch vorhandene leere Verzeichnisse,
relative Pfade, Symlinks/dangling Links und widersprüchliche Selektoren sind Fehler.
Die ältere relative/existing-root-Semantik ist seit L4.2 bewusst nicht kompatibel.
Root und `tmp/` sind capability-/identitätsgebunden; keine Spielsettings oder
globale TMP/TEMP/TMPDIR-Mutation. PNGs und `export.json` werden über eigene
create-new-Stages atomar ohne Überschreiben publiziert und gesynct.

Ein serialer Owner erlaubt höchstens einen ausstehenden Capture-/Encoderjob.
Assets/Barlowglyphen, konkrete Grafik-/Computepipelines, tatsächliche GPUasset-/
Meshuniformversionen und Kameras werden gebunden. Vollständige sichtbare
Spezialisierungen/Queues, Batchsets und alle Originaldrawversuche müssen
vorbereitet/erfolgreich sein; ein anderer PBR-/Shadowtail ersetzt keinen Batch.
Zwei aufeinanderfolgende
beobachtete vorbereitete Renderiterationen und der finale Write/Submit/GPUabschluss
nach3D und UI4 gehen dem eigenen Copy/Map/Unmap voraus. Erst rechtzeitige korrelierte
Fileack zählt, nicht ein Screenshot-Event oder eine feste80/12-Framewartezahl.

### Kleiner lokaler Produktionsplan

Vom Repository-Root; vorhandene lokale Toolchain/Dependencies, kein Netzbezug.
Der folgende Diagnoseeinstieg benutzt dieselben produktiven Interfaces, ist auf
höchstens drei kanonische Shots beschränkt und endet auch bei Erfolg **Exit2/partial**.
Er liefert keine Referenz-/Goldbilder oder numerische Bildabnahme.

```sh
CARGO_NET_OFFLINE=true cargo build --offline --locked -p test_zoo \
  --no-default-features --bins --target-dir target/headless-l4-shots-c2/build

# Dieser Root darf vorher nicht existieren.
target/headless-l4-shots-c2/build/debug/zoo_shots_probe \
  --zoo-headless-export "$PWD/target/headless-l4-shots-c2/demo-fresh" \
  --shots 20,23
# Erwartet: Exit2/partial, zwei Scanner-PNGs + export.json + leeres tmp/.
```

Der normale Einstieg `test_zoo --zoo-headless-export ROOT` würde dagegen alle67
Shots ausführen. **Dieser volle Lauf war auch in C2 nicht beauftragt und wurde nicht
ausgeführt.** Native Export-/Viewer-/Referenzstarts benötigen weiterhin eine neue
konkrete Entsperrungs-/Teilsichtbarkeitszusicherung; C2 hat native Binaries nur
gebaut und den Headlessselektor darin vor Plugins abgelehnt.

Der qualifizierte Headless-P19-Pfad verlangt exakt Metal / integrated_gpu / `Apple M1 Pro`, optional explizite
`--zoo-adapter NAME` und `--zoo-device-type integrated_gpu|discrete_gpu`.
Unbekannte/mehrdeutige oder widersprüchliche Auswahl scheitert ohne Namens- oder
Softwarefallback. Matching `WGPU_BACKEND=metal`, exakter `WGPU_ADAPTER_NAME` und
`WGPU_FORCE_FALLBACK_ADAPTER=0|false` sind zulässig; weitere nichtleere
WGPU-Overrides werden abgelehnt. Im Headlessprofil keine Window-/RawHandleowner.

### Ergebnisse und tatsächlicher Abschluss

Die Export-CLI besitzt einen einzigen kurzlebigen Worker, dessen beide Pipes und
eigene Prozessgruppe; der Viewer bleibt unverändert. JSONprogresszeilen tragen
`zoo_control`, das endgültige äußere Resultat `zoo_result=true`. Die App attestiert
eigene Writer-/Readbackenden, nicht ihren zukünftigen Prozessjoin. Erst der
äußere Owner ergänzt tatsächlichen Wait/Pipe-EOF/Gruppenabschluss und danach
Dateiset, Bytehashes, dekodiertes RGB8-PNG1440×900 und leeres TMP.

30s je Shot einschließlich erster Präparation; kein Phasenreset. Global bleiben
<10000 Updates. Der erste Terminal startet ein einziges gemeinsames10s-Ende für
Map-/Writer-/TLS-/App-/Prozess-/Pipeabschluss. Blockierter TLS-/Stagingtail wird
vom realen Prozessowner begrenzt und bleibt forced/Fehler. Nach Kill nur zuvor
gebundene eigene Stage-Namen/Dev/Inode im unveränderten eigenen TMP bereinigen.
Fremde/substituierte Einträge werden nicht gelöscht; entsprechende Negativläufe
melden getrennte Cleanupfehler und können ehrliche eigene Reste behalten.

- Exit0 nur nach allen67 gültigen Publikationen, Writerabschluss und äußerem Befund.
- Exit2 für gültige interne Teilauswahl sowie frühe CLI-/Root-/Build-/Overrideablehnung.
- Exit1 für technische Fehler oder fehlgeschlagenen/forcierten Cleanup.
- Kooperatives SIGINT/TERM ergibt130/143; erste Ursache und Cleanupstatus bleiben getrennt.
- Früher gequittete Dateien werden bei späterem Fatal nicht rückwirkend gelöscht.

`contact_sheet.py` erzeugt14 abgeleitete JPGs, keine weiteren Exportshots.
Nicht auf einen eingefrorenen Prüfroot schreiben; getrennte Arbeits-/Derivedkopie
verwenden. Historische Aufnahmen bleiben unverändert.

## Direkte Prüfungen

```sh
CARGO_NET_OFFLINE=true cargo test --offline --locked -p test_zoo \
  --no-default-features --tests --target-dir target/headless-l4-shots-c2/build
```

Die13 direkten CPUtests prüfen Bootstrap/Rezepte/Korrelation sowie echte
Datei-/RGB8encoder-/TLSseams; sie starten automatisch keine GPU. Explizite
Produktionsprüfer: `tests/production_runtime.py` für kleine reale Pläne,
`tests/pipeline_runtime.py` für reale PBR-Pending-/Fehler-/Fristläufe mit expliziten
vollständigen Phasensetassertions, `tests/export_early.py` für ausschließlich frühe Negativ-/P19-Aufrufe und
`zoo_p19_probe` für echte Same-class-Adapterablehnung. Die Pythonprüfer verlangen
eine vor Ausführung erstellte aktuelle Source-/Binarybindung.

`tests/bootstrap_runtime.py` ist der **historische L4.2-Bootstrapprüfer**.
Seine Assertions wurden nicht umgedeutet. Nicht gegen die neue normale
Export-CLI starten: deren positiver Aufruf würde jetzt den vollen67-Plan wählen.

Aktuelle lokale Rohbelege stehen unter `target/headless-l4-shots-c2/`, insbesondere
`CURRENT.json`, `inputs/10-final-headless`, `inputs/11-final-native`,
`16-final-pipelines`, `17-final-regression`, `18-final-overviews` und
`19-final-reversed`. Der echte frühzeitige Fortschritt des alten Gates bleibt
unter `02-second-variant-red/` erhalten; C1-/Reviewbelege bleiben unverändert.
Der vollständige [L4-Vertrag und C2-Befund](../docs/headless-plan/L4.md) trennt diese
Workerbelege von unabhängiger Prüfung und den weiterhin offenen ORACLE_LOCK-,
Native-/67er-/Inhalts-/L1–L3-/SDK-/Symbol-/Paketpflichten. Keine Commits oder
Veröffentlichung in C2.
