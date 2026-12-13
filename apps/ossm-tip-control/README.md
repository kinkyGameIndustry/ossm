# OSSM Tip Control

Met OSSM Tip Control koppel je tips aan bewegingen van je OSSM. Je beheert de wachtrij en comfortgrenzen in het paneel, toont een overlay in OBS en kunt één kijker tijdelijk de bediening geven.

## Kies hoe je wilt starten

Installeer **Node.js 22 of nieuwer**. Dubbelklik op macOS op de juiste starter of voer het commando uit in de projectmap.

| Wat wil je doen? | Starter op macOS | Terminal | Instellingen |
|---|---|---|---|
| Live met je echte OSSM en Chaturbate | **Start OSSM Live.command** | `npm start` | `config.json` |
| Je echte OSSM met testtips bedienen | **Start echte OSSM.command** | `npm run sim -- --real` | `sim/.runtime/real.json` |
| Alles proberen zonder machine of account | Via Terminal | `npm run sim` | `sim/.runtime/config.json` |

**Beide Mac-starters kunnen de echte machine laten bewegen.** Kies voor een eerste kennismaking `npm run sim` en open [het testdashboard](http://127.0.0.1:8091/). Alleen de volledig virtuele omgeving maakt bij elke start een nieuwe testconfiguratie.

Laat het terminalvenster open. Draai één omgeving tegelijk, want ze gebruiken standaard allemaal poort `4849` voor kijkerslinks. Gebruik **STOP** om de motor uit te zetten en **Ctrl+C** in de terminal om de app af te sluiten.

[Snel naar OBS](#obs-instellen) · [Kijkerslinks](#bediening-door-een-tipper) · [Problemen oplossen](#problemen-oplossen) · [Testomgeving](#virtuele-testomgeving)

## Echte OSSM koppelen

1. Gebruik firmware met WebSocket-bediening en verbind de OSSM met hetzelfde lokale netwerk als je computer. Zie [firmware en wifi](#firmware-en-wifi).
2. Start de gewenste omgeving één keer om het bestand uit de tabel aan te maken. Sluit af met **Ctrl+C** voordat je het bestand bewerkt.
3. Vul in het bestaande blok `ossm` de waarden van je eigen machine in. Bewaar de aanhalingstekens, ook bij een code die met nul begint.
4. Start dezelfde omgeving opnieuw. Open de volledige **Panel**-link uit de terminal. Controleer of de app verbinding én de bediening heeft.
5. Controleer **Instellingen → Comfortgrenzen**. Maak de bewegingsruimte vrij voordat je **START** bevestigt. De machine kan ook bij een lege wachtrij gaan kalibreren.

| Veld | Wat vul je in? |
|---|---|
| `ossm.url` | `ws://ossm.local/ws` of het lokale IP-adres van de machine, bijvoorbeeld `ws://192.168.1.42/ws` |
| `ossm.key` | De toegangssleutel van 43 tekens uit de QR-link van de M5-remote, tussen `#key=` en `&code=` |
| `ossm.code` | De zes cijfers achter `&code=`. Na elke herstart van de OSSM krijg je een nieuwe code |
| `ossm.reverseDepth` | Standaard `false`. Kies `true` als de fysieke diepte toeneemt wanneer de firmwarepositie daalt |

Een nieuwe controlecode kun je in het paneel invullen met **Instellen**. Die wijziging geldt voor de lopende sessie. Werk ook `ossm.code` in het actieve bestand bij als je de app later met dezelfde code wilt starten.

### Van testtips naar live

Werkt de echte OSSM al met testtips? Sluit de testomgeving af en neem alleen de machinegegevens uit `sim/.runtime/real.json` over in het blok `ossm` van `config.json`. Controleer de comfortgrenzen opnieuw. De testomgeving heeft een eigen tipbron, een vast testtoken en andere poorten.

Live maakt de app `config.json` aan op basis van [config.example.json](config.example.json). **Chaturbate staat standaard uit.** Maak in Chaturbate onder **Settings → Events API** een token aan. Vul in `config.json` de volledige persoonlijke Events API-URL in bij `sources.chaturbate.url` en zet `sources.chaturbate.enabled` op `true`. Start met `npm start` en controleer in de terminal of `chaturbate: verbonden` verschijnt.

Bewaar je configuratiebestanden, QR-link en terminaluitvoer privé. De Events API-URL geeft toegang tot je events. Het paneel en OBS gebruiken hetzelfde geheime toegangstoken.

## OBS instellen

1. Open **Instellingen → OBS-overlay → OBS-URL kopiëren** in de omgeving die je gaat gebruiken.
2. Kies in OBS **Bronnen → + → Browser**. Plak de volledige URL, inclusief `#token=…`. Stel de bron in op **1920 × 1080**.
3. Controleer in de voorvertoning of de overlay reageert. Kopieer de URL opnieuw als je van test naar live wisselt.

| Bestemming | Voorbeeld op dezelfde computer |
|---|---|
| OBS live | `http://127.0.0.1:4747/overlay.html#token=JOUW_TOKEN` |
| OBS met testtips | `http://127.0.0.1:4848/overlay.html#token=sim` |
| Eigen bediening | De **Panel**-link uit de terminal met `/panel.html` |
| Een kijker | Alleen de persoonlijke link met `/c/…` uit het paneel |

`JOUW_TOKEN` is een voorbeeld. Gebruik de kopieerknop of de **Overlay**-link uit de terminal. Opties voeg je achter het token toe, bijvoorbeeld `&side=right&scale=1.2&menu=1`. Het tipmenu met bedragen verschijnt dan op alle sites die deze OBS-bron zien.

Draait OBS op een andere computer? `127.0.0.1` verwijst altijd naar de computer waarop je de link opent. Op een vertrouwd lokaal netwerk kun je `server.host` op `0.0.0.0` zetten, de app herstarten en het lokale IP-adres van de app-computer gebruiken. Daarmee wordt ook het paneel bereikbaar op dat netwerk. Houd de testomgeving lokaal.

## Veiligheid

| Situatie | Wat er gebeurt |
|---|---|
| App gestart | **Hold**. Bij bevestiging gebruikt de app de geldige kalibratie van de OSSM. Na een motorstop of eerste inschakeling kalibreert hij eerst, ook met een lege wachtrij |
| PAUZE (knop of spatie) | Motor blijft ingeschakeld bij een normale pauze. De kalibratie blijft geldig, actietimers staan stil en tips blijven binnenkomen |
| STOP (knop of Esc) | Motor uit. Met **START** en bevestiging kalibreer je opnieuw |
| Huidige overslaan | Beëindigt een gewone actie. Een kijkersbeurt gaat met de resterende tijd naar achteren. Overslaan geeft geen motorstop |
| Pauze of stop via de M5-remote | Hold. Hervatten in het paneel, of op de remote als *meedoen met de remote* aan staat |
| Verbinding weg, app vastgelopen of gecrasht | De **firmware** stopt de machine zelf (heartbeat 2 s). De app blijft in hold, ook als de verbinding terugkomt |
| Storing op de machine | Hold |
| Hervatten | Eerst wordt de startsnelheid ingesteld (0, of half met *halve snelheid*), 300 ms later hervat de machine. Daarna loopt de snelheid geleidelijk op |
| Elke instelling | Begrensd door `limits` (comfortgrenzen) en daarna door de machinegrenzen in de firmware |
| Wachtrij leeg | Na START blijft de gekalibreerde machine klaarstaan. Na een tipactie volgt het ingestelde rustgedrag |

Stel de grenzen in en test ze **voordat** je live gaat.

## Instellingen voor de streamer

Kies **Instellingen** in het paneel en open een categorie via het zijmenu of de keuzelijst op je telefoon.
Je kunt van categorie wisselen zonder wijzigingen te verliezen. Een actieve dieptetest stopt bij het verlaten van Comfortgrenzen.
Houd de muis twee seconden boven een knop voor uitleg. Tik op **?** voor een patroonvoorbeeld.
**Alles opslaan** geldt meteen voor alle categorieën, ook tijdens een stream,
en wordt bewaard in het bestand van de gekozen omgeving. De server controleert en begrenst alles wat de pagina stuurt.

| Categorie | Wat stel je hier in? |
|---|---|
| Comfortgrenzen | Snelheid, dieptebereik, slaglengte, opbouw en versnelling voor muisbediening en dieptetest |
| Gedrag & wachtrij | Rustgedrag, hervatten, M5-remote, tips tijdens pauze en maximale wachtrij |
| Tipmenu | Tokenbereik, patroon, beweging, duur en wat er bij een volgende tip gebeurt |
| Tipdoelen | Bedrag per doel en een eventuele beloning |
| Kijkerslinks | Goedkeuring, patronen, muisbediening, limieten en geldigheid |
| Sites | Omrekenfactor per site bij multistreamen |
| OBS-overlay | Positie, grootte, namen, laatste tips, slagbalk, tipmenu en de URL voor OBS |

### Diepte testen

Bij **Comfortgrenzen** stel je minimale en maximale diepte in met de twee handgrepen op één balk.
Zet **Live dieptetest** aan en kies Minimum of Maximum. De OSSM gebruikt zijn bestaande
kalibratie om langzaam naar de gekozen positie te bewegen. Na een motorstop homet hij eerst. De balk toont ook de
positie die de firmware aan de motor aanstuurt, in procenten
en millimeters. Verlaag je het doel terwijl de OSSM nog naar het vorige diepere doel beweegt, dan
remt hij af en beweegt hij met dezelfde kalibratie naar het nieuwe doel.
Meet de firmware de rail bij het homen, dan gebruikt de app het gemeten bereik uit de live status.
0% is het ondiepe uiteinde en 100% het diepe uiteinde van het gemeten bereik.
Als de fysieke diepte van je opstelling toeneemt terwijl de firmwarepositie daalt,
zet je `ossm.reverseDepth` op `true` in de configuratie en herstart je de app.
De millimeters op de pagina blijven ten opzichte van het firmware-nulpunt.
Beide dieptegrenzen gelden voor het diepste punt van de slag. De slaglengte bepaalt hoe ver
de OSSM terugtrekt.
De gekozen waarde bewaar je met **Opslaan**. Zet de schakelaar uit om
de beweging te pauzeren. De tipbesturing hervat daarna via het paneel.

## Bediening door een tipper

Een tipmenu-regel van het soort **Controle door tipper** (bijv. 300+ tokens = 3 minuten) laat één
kijker de machine zelf bedienen via een eenmalige link.

1. De tip komt binnen. Het paneel toont **dave kocht 3 min controle** met *Goedkeuren / Weigeren*
   (of de link staat meteen klaar bij automatisch goedkeuren).
2. Het paneel toont de link met *Link kopiëren*. Stuur hem in een privébericht naar de tipper.
3. De kijker opent de link en ziet de resterende tijd, de machinebalk en de toegestane patronen. Met **?** bekijkt de kijker een bewegingsvoorbeeld. De animatie is een simulatie van het patroon.
4. Zodra de kijker aan de beurt is, telt speeltijd met een geopende pagina mee. Bij handmatige bediening met `move` telt de tijd tijdens het slepen. Is de kijker afwezig, dan gaat de wachtrij na de ingestelde wachttijd verder.
5. Jij kunt altijd **Afpakken**. Jouw PAUZE en STOP zetten zijn bediening en tijd stil. Met **HERVAT** geef je dezelfde kijker de bediening terug. Bij muisbediening moet de kijker opnieuw slepen.
6. Met **Huidige overslaan** schuif je de lopende kijkersbeurt door naar het einde van de wachtrij. Dezelfde link en resterende tijd blijven geldig. Tijdens het wachten staat de bediening stil.

### Snelheid en muisbediening

Bij een patroon kiest de kijker de snelheid als percentage van de toegestane snelheid. De laagste van de kijkerslimiet en je comfortgrens geldt. Bij een kijkerslimiet van 35% en een comfortgrens van 50% komt de schuif op 100% dus overeen met 35% van de machinesnelheid. **Beweging** toont de actuele snelheid in mm/s. Die varieert tijdens een slag. Diepte en slag kun je apart beschikbaar maken.

Schakel **Instellingen → Kijkerslinks → Muisbediening toestaan** in en sla op. De kijker kiest **Muisbediening**, houdt de muis of vinger ingedrukt op de machinebalk en sleept binnen het gekleurde bereik. De positie bepaalt het doel. De snelheidsschuif verdwijnt en **Volgsnelheid max** toont de bovengrens. Laat los om geen nieuwe doelen meer te sturen. Kies een patroon om terug te schakelen.

Firmware met `manual: true` en `move` kan een nieuw doel aannemen terwijl de machine nog beweegt en houdt het laatste doel vast. Oudere firmware gebruikt **Simple Stroke** en pauzeert bij loslaten. Dat kan schokkeriger aanvoelen. Bij geschikte firmware regel je onder **Comfortgrenzen** ook de versnelling voor muisbediening en de dieptetest.

### Toegang en privacy

- De link (144 bits willekeurig) werkt in één browserprofiel. Een ander profiel krijgt "al geopend".
- Een link die niet op tijd geopend wordt, verloopt.
- De bediener stuurt nooit de machine zelf aan. Zijn keuze is een actie voor de tip engine, met
  eigen maxima die nooit boven je comfortgrenzen uitkomen, en met geleidelijk opbouwen.
- De bedieningspagina draait op een **eigen server** (`server.remotePort`, standaard 4849) die
  alleen `/c/<token>` kent. Panel, instellingen en API zijn daar niet bereikbaar. Strikte
  Content-Security-Policy, geen referrer, niet indexeerbaar.

### Gratis testen via internet zonder routerinstellingen

1. Installeer [cloudflared](https://developers.cloudflare.com/tunnel/downloads/) op de computer waarop de app draait. Op macOS met Homebrew gebruik je `brew install cloudflared`. Controleer met `cloudflared --version` of het programma gevonden wordt.
2. Open **Kijkerslinks → Testtunnel starten** in het paneel en bevestig. Wacht tot het tijdelijke adres op `trycloudflare.com` verschijnt. Je hebt geen account, domein of inkomende routerpoort nodig.
3. Keur de controletip goed. Kopieer de persoonlijke link bij de naam van de kijker en stuur die privé. Alleen het eerste browserprofiel dat de link opent krijgt toegang. **Zelf testen** neemt die toegang dus zelf in gebruik.
4. Klik op **Tunnel stoppen** om alle goedgekeurde kijkerslinks in te trekken. Ook als het tunnelproces onverwacht stopt worden die links ingetrokken. Nog niet goedgekeurde aanvragen blijven staan. Bij een volgende start krijg je een nieuw adres.

De tunnel gebruikt uitsluitend de aparte kijkersserver. Deel nooit de paneel- of OBS-link. Het tijdelijke adres blijft buiten de opgeslagen instellingen. Cloudflare verwerkt de verbinding en kan de URL zien. Gebruik [Quick Tunnels](https://developers.cloudflare.com/tunnel/get-started/quick-tunnels/) voor tijdelijke tests. Er is geen beschikbaarheidsgarantie. Bij een bestaande cloudflared-configuratie kan Quick Tunnel weigeren te starten.

Quick Tunnels ondersteunen geen Server-Sent Events. De kijkerspagina vraagt daarom via dit adres regelmatig de actuele stand op. Na 1,2 seconde zonder nieuwe aanvraag telt de kijker als afwezig. Bij een trage verbinding of een tabblad op de achtergrond kan de beurt daardoor pauzeren. Lokale verbindingen gebruiken nog steeds de normale liveweergave.

In het dashboard van de testomgeving staat een blok *Kijker met controle*. Tip met het voorbeeldmenu 300 of
meer tokens, keur goed in het paneel, en klik *Open de nieuwste controlelink als kijker*.

## Tipmenu en goals

- `tipMenu`: per item `min`/`max` (tokens), `pattern` (naam zoals de machine hem meldt, bijv.
  `"Teasing Pounding"`), `speed`/`depth`/`stroke` (0..1), `sensation` (-1..1), `seconds`, en `mode`:
  - `queue`: achteraan in de wachtrij;
  - `replace`: vervangt de huidige actie;
  - `stack`: dezelfde actie die al loopt, krijgt er tijd bij.
- `goals`: opeenvolgende doelen in tokens. Met `action` komt er een actie in de wachtrij zodra het doel bereikt is.
- `idle`: optioneel. Een actie voor als de wachtrij leeg is, anders pauzeert de machine.
- `sites.<site>.tokenValue`: omrekenfactor als je op meerdere sites tegelijk streamt.

De beschikbare patronen komen van de verbonden firmware. Controleer na een firmwarewissel of de patronen uit je tipmenu nog beschikbaar zijn.

## Problemen oplossen

| Wat zie je? | Wat controleer je eerst? |
|---|---|
| Testtips werken, live koppelen lukt niet | Controleer `ossm` in `config.json` en sluit de testomgeving af. Zie [Van testtips naar live](#van-testtips-naar-live) |
| De OSSM is onbereikbaar | Controleer wifi en probeer het lokale IP-adres met `ws://` en `/ws` in het actieve bestand |
| Wel verbonden, **START** blijft grijs | Geef de bediening vrij in andere apps. Vul de actuele zescijferige code in en kies **Instellen**. Beëindig een actieve dieptetest |
| Tips komen binnen, maar de machine wacht | Lees de melding bovenaan het paneel. Controleer de wachtrij, het tokenbereik en of je na een pauze of storing moet hervatten |
| `EADDRINUSE` bij het starten | Sluit de vorige sessie met **Ctrl+C**. Ook live en test delen de kijkerspoort `4849` |
| OBS toont niets | Open het paneel via de terminal en kopieer de OBS-URL opnieuw. Controleer de poort en het volledige token |
| Kijkerslink begint met `127.0.0.1` | Start de testtunnel, wacht op het publieke adres en kopieer de persoonlijke link opnieuw |
| Testtunnel start niet | Controleer `cloudflared --version` en de foutmelding in de terminal. Controleer of een bestaande cloudflared-configuratie Quick Tunnels verhindert |
| Muisbediening ontbreekt of hapert | Controleer de schakelaar, een bruikbaar dieptebereik, **Simple Stroke** en de firmwareondersteuning voor `move`. Vergelijk lokaal met de tunnel via een nieuwe testlink |

## Firmware en wifi

De fysieke koppeling vereist ossm-rs met de `websocket`-feature (`OSSM_WEBSOCKET=1`). Zie [WebSocket-telemetrie in de firmwarebron](https://github.com/kinkyGameIndustry/ossm/tree/feat/websocket-telemetry) voor de oorspronkelijke implementatie.

De lokale Improv-build op commit `422b2fb` ondersteunt wifi-instelling via **Improv via BLE** in onder meer Home Assistant. Dat kan bij stilstand wanneer Bluetooth beschikbaar is, bijvoorbeeld zonder werkende thuiswifi. Na een geslaagde verbinding en zodra de motor uit staat, herstart deze build zonder Bluetooth. Gebruik daarna de nieuwe controlecode in het paneel.

De lokale buildnotities staan in `firmware/v3-beta/README.md` als die map aanwezig is. **Deel de lokale firmwarebestanden niet.** Ze kunnen de toegangssleutel en wifi-gegevens bevatten.

## Virtuele testomgeving

Alles virtueel, zonder machine en zonder camsite-account:

| Onderdeel | Wat het is | Adres |
|---|---|---|
| Virtuele OSSM | De **echte firmware-kern** (motion controller, Ruckig, pattern engine, homing) uit de firmware-repo, gecompileerd naar WebAssembly, achter hetzelfde versleutelde WebSocket-protocol als de firmware. Met een M5-remote en storingen (WiFi weg, bevroren netwerk, vertraging, motorstoring, herstart met nieuwe code) | http://127.0.0.1:8090 |
| Nep-camsite | Een Chaturbate-achtige Events API (test de echte Chaturbate-koppeling) en een "Stripchat"-route via `/api/tip` (zoals de geplande extensie). Kijkers, tipbot, bursts, API-storing | http://127.0.0.1:8091/cam.html |
| Tip Control | Deze app, met een eigen testconfiguratie | http://127.0.0.1:4848 |
| **Dashboard** | Alles op één scherm, met de stream zoals OBS hem uitzendt (camerabeeld met overlay) | **http://127.0.0.1:8091** |

**Met Docker** (drie containers, de firmware wordt tijdens het bouwen opgehaald en gecompileerd):

```sh
npm run sim:docker            # docker compose -f sim/docker-compose.yml up --build
```

**Zonder Docker** (Node.js 22 of nieuwer; de firmware-WebAssembly wordt eenmalig gebouwd met Docker):

```sh
npm run sim:build             # firmware-kern -> sim/virtual-ossm/pkg (eenmalig)
npm run sim                   # start alles, open http://127.0.0.1:8091
npm run sim -- --js           # zonder WebAssembly: een eenvoudig JavaScript-model
```

Alleen de virtuele machine begint met controlecode `123456`. Na **Herstart machine** staat de nieuwe code op de machinepagina. Vul die in het paneel in. Zonder gebouwde WebAssembly kiest `npm run sim` automatisch het eenvoudigere JavaScript-model.

Firmware-bron: `kinkyGameIndustry/ossm`, branch `feat/websocket-telemetry`. Een andere kies je met
`docker build --build-arg FIRMWARE_REF=...` (zie `sim/Dockerfile`).
Met je eigen lokale firmware-checkout naast dit project (`../ossm-nextgen/ossm-new`): `npm run sim:build:nextgen`. Haal eerst grote `target`-mappen weg of kopieer de bron zonder `target`; die worden anders mee naar Docker gestuurd.

**Tests:**

```sh
npm test                      # unit tests van de tip engine
npm run sim:test              # end-to-end: start de testomgeving en doorloopt de scenario’s
```

De scenario's: verbinden, tip vóór de start, START → kalibreren → opbouwen, Stripchat-route,
pauze via de M5-remote, bevroren netwerk (de heartbeat stopt de machine), WiFi weg, herstart met
nieuwe code, motorstoring, een burst van tips, STOP binnen 0,3 s, langzaam hervatten na pauze,
pauze tijdens een rustmoment van Stop'n'Go, foute instellingen, instellingen die meteen gelden,
en bediening door een tipper via de publieke server (eenmalige link, tweede apparaat geweigerd,
grenzen, afpakken).
Controleer in de testuitvoer welke firmwaretests zijn overgeslagen.

**Firmware-wijzigingen testen:** zet een firmware-checkout in `firmware/ossm` en bouw daaruit:

```sh
npm run sim:build:local       # firmware/ossm -> sim/virtual-ossm/pkg
```

## Historische metingen in de simulator

Onderstaande resultaten komen uit de simulatie van `fix/fast-stop-and-resume-speed`. Ze beschrijven die specifieke firmwareversie. De stopafstand en stoptijd van een fysieke machine kunnen afwijken.

| Probleem | Oorzaak | Voor | Na |
|---|---|---|---|
| STOP tijdens een langzame beweging | De stop erfde de jerk-limiet van de slag (∝ snelheid³, bijv. 10 mm/s³ bij 9 mm/s) | 5,5 s, 9 mm doorschuiven, snelheid liep eerst op | 10 ms, 0,03 mm |
| STOP bij gemiddelde snelheid (0,3) | Idem | 470 ms, 52 mm | 20 ms, 2 mm |
| STOP bij volle snelheid | Idem | 130 ms, 49 mm | 30 ms, 11 mm |
| Hervatten na pauze op de oude snelheid | Nieuwe snelheid werd tijdens de pauze weggegooid, en de pattern engine stuurt wijzigingen pas na max. 250 ms door | 180 mm/s | 1 mm/s, daarna opbouwen |
| Pauze tussen twee slagen (bijv. rust in Stop'n'Go) | Ongeldige overgang `Ready → Pause`: de engine stopte in plaats van te pauzeren | Gestopt | Gepauzeerd |
| Hervatten tijdens het afremmen naar de pauze | Ongeldige overgang: de engine stopte | Gestopt | Gaat verder |
| STOP of pauze vlak na het homen | Ongeldige overgang in `PostHome`: de motor bleef aan | Motor bleef aan | Stopt / pauzeert |
| Stop die nooit afrondt (issue #218) | Ruckig-fouten werden stil genegeerd | Kon blijven hangen | Na uiterlijk 0,5 s positie vasthouden |

## Grenzen van de huidige koppeling

- In de lokale bronversie onder `firmware/ossm` negeert `PatternSender::send` een mislukte `try_send`. Bij een volle wachtrij kan ook een stopopdracht verloren gaan. Controleer welke firmware je gebruikt en houd een fysieke stopmogelijkheid binnen bereik.

- Eén client tegelijk kan de WebSocket-bediening hebben. De M5-remote via ESP-NOW kan daarnaast een pauze of stop geven.
- De app past de comfortgrenzen toe op de opdrachten die ze zelf verstuurt. Controleer de instellingen opnieuw wanneer je van bediening wisselt.
- Chaturbate heeft een ingebouwde Events API-koppeling. De Stripchat-route in het testdashboard simuleert een verzoek naar `POST /api/tip`. Voor echte tips van andere sites is een aparte integratie nodig.
