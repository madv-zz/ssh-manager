# Overstappen van Xshell, MobaXterm of PuTTY

Ook in het [Engels](migration.en.md). De rest staat in de
[handleiding](manual.nl.md).

## Wat wordt overgenomen

| | PuTTY | MobaXterm | Xshell |
|---|---|---|---|
| SSH-sessies (naam, adres, poort, gebruiker) | ja | ja | ja |
| Telnetsessies | ja | ja | ja |
| Seriële sessies | ja | nee | nee |
| Mappen | - | ja | ja |

De **hostsleutels** van PuTTY kunnen ook worden overgenomen (zie hieronder).

Niet overgenomen: **wachtwoorden**, sleutelbestanden, proxy, tussenstation, poortdoorsturing, commando's na het inloggen en alle instellingen
voor het uiterlijk. RDP, VNC en andere soorten sessies worden overgeslagen. Het
voorbeeld noemt wat elke host verliest.

## Importeren

Je hebt een kluis nodig. Open **Instellingen, Hosts importeren**, geef het pad van
het bestand of de map, klik **Laat zien wat erin zit**, controleer de lijst en
klik dan **N hosts importeren**. Vóór die laatste klik wordt niets opgeslagen.

### PuTTY

Op de computer waar PuTTY staat klik je **PuTTY op deze computer lezen**. Dat
leest de sessies en geaccepteerde hostsleutels uit het register (Windows) of uit
`~/.putty` of `~/.config/putty` (Linux). Daar wordt niets gewijzigd.

Vanaf een andere computer:

- Windows: exporteer en geef het pad van het `.reg`-bestand:

  ```
  reg export HKCU\Software\SimonTatham\PuTTY putty.reg
  ```

- Linux: kopieer `~/.putty` en geef het pad van die map, of van de map
  `sessions` of het bestand `sshhostkeys` daarin.

"Default Settings" is geen sessie en blijft weg.

Over **hostsleutels** beslis je los van de hosts, met **N hostsleutels
vertrouwen**. Elke sleutel staat er met zijn vingerafdruk. Alleen nieuwe worden
toegevoegd; een sleutel die afwijkt van een al bekende, of ingetrokken is, wordt
nooit overgenomen. Bij een vertrouwde sleutel verbindt het programma zonder te
vragen, dus vertrouw alleen sleutels uit een bron die je vertrouwt.

**Pageant:** op Windows worden de sleutels in Pageant gebruikt als
`SSH_AUTH_SOCK` en `IdentityAgent` geen andere agent noemen.

### MobaXterm

Exporteer je sessies naar een `.mxtsessions`-bestand, of geef het pad van
`MobaXterm.ini`; alleen de bladwijzers daarin worden gelezen.

### Xshell

Geef een `.xsh`-bestand, of de map daarmee. Een geëxporteerd `.xts`-bestand is een
zip-archief: pak het eerst uit en geef de map.

## Na het importeren

- Een host waarvan de naam al bestaat wordt overgeslagen, of krijgt de map voor
  de naam.
- Geïmporteerde hosts staan onder hun map, of onder `import`. Ze hebben geen tag,
  dus geen productiemarkering en geen soort apparaat.
- **Tussenstations en extra instellingen:** zet die in `~/.ssh/config` onder het
  **adres** van de geïmporteerde host:

  ```
  Host switch1.example.com
      ProxyJump admin@jump.example.com
      Tag vrp-prod
  ```

  Bij een geïmporteerde host telt zo'n `Tag` alleen voor `tag:`-patronen
  (sleutels, wachtwoorden, uitzonderingen); hij geeft geen productiemarkering,
  soort apparaat of sessielog.
- **Sleutels:** geef in **Instellingen, Kluis** het pad van je sleutelbestand
  (`.ppk` of OpenSSH), klik **Importeren** en noem de hosts waarvoor hij is.
  Versleutelde `.ppk`-bestanden van de oude versie 2 zijn niet getest. Of wijs met
  `IdentityFile` naar een OpenSSH-sleutel.
- **Wachtwoorden:** typ ze bij de eerste keer inloggen en vink **Onthouden in de
  kluis** aan.
- **Hostsleutels:** staat de sleutel niet in `~/.ssh/known_hosts` en is hij niet
  uit PuTTY overgenomen, dan vraagt de eerste verbinding erom. Vergelijk de vingerafdruk; accepteer niet blind.
- **Oude apparatuur** vraagt een uitzondering, zie de
  [handleiding](manual.nl.md#oude-algoritmes-en-telnet). Elke telnethost ook.

## Gewoontes

Kies je oude programma bij **Instellingen, Toetsen en muis**:

| | Xshell | MobaXterm | PuTTY |
|---|---|---|---|
| Selecteren kopieert | nee | ja | ja |
| Rechterknop | menu | plakt | plakt |

Kopiëren en plakken kan ook met Ctrl+Shift+C en Ctrl+Shift+V. Meerdere regels
plakken vraagt altijd eerst.

| Je gebruikte | Hier |
|---|---|
| Snel verbinden | het veld `gebruiker@host` linksboven |
| Sessiebeheer, bladwijzers | de hostlijst met zoeken en favorieten |
| Invoerbalk voor meerdere regels | het regelpaneel, Ctrl+Shift+L |
| Naar alle sessies sturen | de vinkjes naast de tabbladen ([multi-send](manual.nl.md#multi-send)) |
| SFTP-venster | **Bestanden** |
| Tunnels, X11 | **Tunnels**, met doorsturingen uit `~/.ssh/config` ([tunnels](manual.nl.md#tunnels-en-x11)) |
