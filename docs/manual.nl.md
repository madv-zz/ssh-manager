# Handleiding

Ook in het [Engels](manual.en.md). Kom je van Xshell, MobaXterm of PuTTY, lees
dan ook de [migratiehandleiding](migration.nl.md).

> **Voorversie.** Het programma is niet extern op beveiliging beoordeeld.
> Vertrouw het nog geen echte inloggegevens toe. Zie
> [wat niet getest is](#wat-niet-getest-is).

De knopnamen hieronder zijn die van de Nederlandse schermen. Alle namen onder
`example.com` zijn voorbeelden.

## Het programma krijgen

Er is nog geen gepubliceerde uitgave. Bouw het uit de broncode; op Linux is alleen
Docker nodig. In een kopie van de repository:

Een uitgave heeft twee downloads: de **basisversie**, zonder VNC, extern
bureaublad en git, en de **volledige** (bestandsnamen die op `-full` eindigen)
met alle drie. Elk werkt zichzelf alleen bij met zijn eigen soort; wil je
wisselen, download dan de andere en zet die over het programma. De basisversie
zelf bouwen, in een kopie van de repository:

```sh
dev/release.sh sh -ec 'scripts/build-release.sh; mkdir -p target/dist
    cp "$CARGO_TARGET_DIR"/dist/* target/dist/'
```

Het programma is daarna `target/dist/ssh-manager`, gebouwd voor Ubuntu 22.04,
Debian 12 en nieuwer (x86-64). De volledige versie:

```sh
dev/release.sh sh -ec 'scripts/build-release.sh full; mkdir -p target/dist-full
    cp "$CARGO_TARGET_DIR"/dist-full/* target/dist-full/'
```

Windows-versies maakt de releaseworkflow; zelf
bouwen op Windows wordt hier niet beschreven. Op Windows moeten de `.exe` en de
`.dll`-bestanden ernaast bij elkaar blijven.

Zet het programma in een map waarin je mag schrijven, bijvoorbeeld op een
USB-stick, en start het. Er wordt niets geïnstalleerd. Alles wat het bewaart
staat in een map `data` naast het programma, nooit in je gebruikersprofiel. Je
SSH-bestanden in `~/.ssh` (Windows: `%USERPROFILE%\.ssh`) leest het wel, maar het
schrijft ze nooit.

Ondersteund: x86-64 Linux vanaf Ubuntu 22.04 en Debian 12, Windows 11 en Windows
Server 2025. **Windows 10 wordt niet ondersteund.** Op Windows ouder dan 11 24H2
blijft er een consolevenster achter het programma staan.

## De eerste keer

De taal volgt je systeem (Nederlands of Engels).

De eerste start is een instelling in vijf stappen. Met **Instellen overslaan**
(of Esc) ga je eruit; er wordt dan niets gelezen.

1. **Weergave:** taal, thema en **Tekstgrootte** (Klein, Normaal, Groot).
2. **Kluis aanmaken.** Typ een **Hoofdwachtwoord** van minstens 15 tekens (dat
   vraagt NIST SP 800-63B van een wachtwoord dat alleen gebruikt wordt), typ het
   **Nogmaals** en klik **Aanmaken**. In de kluis staan sleutels, wachtwoorden,
   onthouden hostsleutels, geïmporteerde hosts en instellingen, versleuteld.
   Raak je het wachtwoord kwijt en heb je geen herstelcode, dan is de inhoud
   verloren. **Doorgaan zonder opslaan** (of Esc) kan ook, maar dan wordt niets
   bewaard en zijn de vensters voor kluis, import, lijst, NetBox, commando's en
   logs er niet.
3. **Welk programma ben je gewend?** **Xshell**, **MobaXterm**, **PuTTY** of
   **Linux**. Dit bepaalt wat selecteren en de muisknoppen doen (zie
   [Toetsen en muis](#toetsen-en-muis)).
4. **Waar komen je hosts vandaan?** Niets staat aangevinkt: je SSH-configuratie,
   een import uit een ander programma, NetBox of een gedeelde lijst. Voor de
   laatste drie is een kluis nodig.
5. **Klaar:** wat er gaat gebeuren. Vóór **Voltooien** wordt niets gelezen.

Latere starts tonen **Kluis openen**: typ het wachtwoord en klik **Openen**.

Het venster heeft een menubalk, een werkbalk, links de hostlijst, tabbladen
boven de terminal en een statusregel met de sessie en de grootte van de terminal.

- **Beeld:** **Thema** (Systeem, Licht, Donker), **Tekstgrootte**,
  **Terugbladeren** (1000, 5000, 10000 of 50000 regels per sessie; minder gooit de
  oudste regels weg, meer kost meer geheugen), **Taal**, **Toetsen en muis**.
- **Extra:** **Mijn SSH-configuratie gebruiken**, **Kies waar hosts vandaan
  komen…** en, met een kluis, **Sessielogs**, **Commando's**, **Kluis**,
  **Profielen**, **Aliassen**, **Hosts importeren**, **Gedeelde lijst…** en **NetBox**.
- **Help:** **Updates**, **Alles wissen** en de versie.

De vensters hiervan (en Bestanden en Tunnels) zijn eigen vensters: je kunt ze
overal neerzetten, ook op een ander scherm. De sluitknop van het systeem sluit ze.

## Verbinden

Drie manieren:

- Typ `gebruiker@host` in het veld linksboven en druk op Enter. Dit veld kent
  geen poort: `host:22` wordt als hostnaam gelezen. Zet de poort in je
  SSH-configuratie.
- Dubbelklik op een host in de lijst, of ga er met het toetsenbord heen en druk
  op Enter.
- Vanaf de opdrachtregel: `ssh-manager connect [GEBRUIKER@]HOST [-p POORT] [-i SLEUTELBESTAND]`.

### Waar hosts vandaan komen

De lijst toont de hosts uit `~/.ssh/config`, geïmporteerde hosts, en hosts die je
uit een gedeelde lijst of NetBox hebt geaccepteerd. Het programma heeft geen
formulier om één host toe te voegen: zet hem in je SSH-configuratie en herstart.
Klik met rechts op een geïmporteerde host om naam, adres, gebruiker of poort te
**Bewerken**, of hem uit de lijst te **Verwijderen**.

De SSH-configuratie wordt alleen gelezen als je daarvoor koos, bij het
instellen of bij Extra. Zonder die keuze geldt het onderstaande niet.

```
Host switch1
    HostName switch1.example.com
    User admin
    Port 2222
    ProxyJump jump.example.com
    Tag vrp-prod
```

Uit de configuratie worden toegepast: `HostName`, `User`, `Port`, `IdentityFile`,
`IdentitiesOnly`, `IdentityAgent`, `UserKnownHostsFile`, `HostKeyAlias`,
`ProxyJump`, `ProxyCommand`, `ServerAliveInterval`, `ServerAliveCountMax`, `Tag`,
`Host`, `Match` en `Include`; oude algoritmes alleen met een
[uitzondering](#oude-algoritmes-en-telnet). De meeste andere opties worden niet
gebruikt; mislukt het verbinden, dan noemt de terminal ze. `LocalForward`, `RemoteForward` en
`DynamicForward` staan bij [Tunnels](#tunnels-en-x11).

Een commando uit `ProxyCommand` of `Match exec` draait pas nadat je bij **Een
commando op deze computer uitvoeren?** op **Uitvoeren** klikt.

### De hostlijst

- **Hosts zoeken** filtert op naam, adres, tag en locatie.
- **Groeperen op** Bestand, Locatie of Tag.
- De ster maakt een favoriet. **Favorieten** en **Recent** staan bovenaan.
- Hebben twee hosts dezelfde naam, dan staat bij elk het adres, en een
  favoriet of recent gebruik van die naam toont ze allebei.
- Een tag `production`, `prod` of eindigend op `-prod` maakt de host rood, met de
  regel **PRODUCTIE: …** boven de terminal.
- Een tag met `vrp`/`huawei`, `comware`/`h3c`, `cisco`/`ios`, `junos`/`juniper` of
  `linux`/`debian`/`ubuntu` bepaalt het soort apparaat voor kleuren en
  [regel voor regel](#regel-voor-regel-versturen).
- Deze markeringen gelden hoe je de host ook opent, ook voor geïmporteerde hosts
  en via het veld `gebruiker@host`. Een vermelding in je SSH-configuratie met
  `HostName` markeert en logt ook sessies naar dat adres; `tag:`-patronen voor
  sleutels, wachtwoorden en uitzonderingen nemen de tag zo niet over. Productie
  gaat voor.

### Hostsleutels

Bij een bekende sleutel (`~/.ssh/known_hosts`, of onthouden in de kluis) wordt
direct verbonden. Een onbekende toont **Onbekende hostsleutel** met de
vingerafdruk. Vergelijk die met een vertrouwde bron en kies **Niet verbinden**,
**Deze keer vertrouwen** of **Vertrouwen en onthouden**. Een gewijzigde of
ingetrokken sleutel wordt geweigerd; er is geen knop om dat te omzeilen. Staat de
sleutel in `known_hosts`, haal daar dan de oude regel weg nadat je dit hebt
gecontroleerd. Een in de kluis onthouden sleutel verwijder je in **Extra,
Kluis**, onder **Onthouden hostsleutels**: **Verwijderen**, daarna **Deze
hostsleutel verwijderen**.

### Inloggen

In deze volgorde: kluissleutels waarvan de hostpatronen de host noemen; de
sleutelbestanden uit de configuratie (of `id_ed25519`, `id_ecdsa`, `id_rsa`), via
de SSH-agent als die ze heeft; de andere kluissleutels zonder patronen; andere
sleutels uit de agent (niet bij `IdentitiesOnly`); een wachtwoord. De agent is die
uit `SSH_AUTH_SOCK` of `IdentityAgent`; op Windows, als geen van beide er een
noemt, Pageant van PuTTY.

Een versleuteld sleutelbestand vraagt om de wachtwoordzin. Bij een wachtwoord kun
je **Onthouden in de kluis** aanvinken; klik **Inloggen**. Inloggen met een tweede
vraag, zoals een eenmalige code, wordt niet ondersteund.

Een zo onthouden wachtwoord gaat alleen naar de poort waarvoor je het typte; op
een andere poort meldt de terminal dat en wordt er opnieuw gevraagd. Een
wachtwoord dat je met de hand toevoegt is voor elke poort.

Is een sessie beëindigd, dan verbind je opnieuw met Enter.

## Profielen

Een profiel geeft een groep hosts een standaard gebruiker, sleutel en
apparaattype, voor wie dat niet in een SSH-configuratie heeft staan. Klik
**Extra**, **Profielen**. Geef een **Profielnaam** en **Hostpatronen**
(zoals `sw-*, *-core*, *-olt-*`) en/of een **Tag**, en naar wens een
**Gebruikersnaam**, een **Sleutel uit de kluis** en een **Apparaattype**. Het
formulier zegt bij hoeveel hosts in de lijst het past. Klik **Toevoegen**.
**Wijzigen** zet een profiel terug in het formulier (**Profiel opslaan** of
**Annuleren**), **Omhoog** en **Omlaag** bepalen de volgorde, **Verwijderen** en
dan **Echt verwijderen** haalt het weg.

- Een profiel geldt voor hosts uit elke bron en voor springhosts. Het kijkt naar
  de naam in de lijst en naar het adres. De patronen werken als bij sleutels en
  wachtwoorden: `*`, `?`, `!` sluit uit, hoofdletters tellen. Een host die aan de
  patronen of aan de tag voldoet, past.
- Wat je typt, wat bij de host is ingesteld, de SSH-configuratie en de lijst gaan
  voor. Een sleutel uit een profiel wordt alleen gebruikt als je er zelf geen
  geeft en de configuratie geen `IdentityFile` heeft. Een apparaattype dat de tag
  al zegt, gaat ook voor, behalve bij een tag uit een gedeelde lijst: daar gaat
  het apparaattype van jouw profiel voor.
- Een gedeelde lijst kiest de namen, adressen en tags van haar hosts, en dus
  welk profiel erbij past. Bij het beoordelen van een lijst staat bij elke
  nieuwe of gewijzigde host die van een profiel een gebruiker of sleutel zou
  krijgen dat vermeld, en **Alles zonder waarschuwing accepteren** slaat die
  over.
- Daarna geldt per onderdeel (gebruiker, sleutel, apparaattype) het eerste
  passende profiel in jouw volgorde dat het invult.
- Een profiel kan geen oude algoritmes toestaan en bevat geen wachtwoorden,
  uitzonderingen of springhosts. Het staat in de kluis; een gedeelde lijst kan er
  geen toevoegen of wijzigen.
- Gebruiker en sleutel tellen voor SSH, ook VNC via SSH; niet voor Extern
  bureaublad.

## Werken in de terminal

### Tabbladen en vakken

Elke sessie is een tabblad; **x** sluit het. **Naast elkaar** en **Onder elkaar**
tonen tot zes terminals tegelijk. Is het venster gesplitst, dan heeft elk vak
zijn eigen rij tabbladen, en `>` wijst het vak met het toetsenbord aan. Een nieuw
tabblad opent in dat vak. Klik met rechts op een tabblad en kies **Naar vak** om
het te verplaatsen; vakken tellen van links naar rechts en van boven naar beneden.
Een vak verdwijnt met zijn laatste tabblad. **Vak sluiten** haalt een vak weg; de
tabbladen blijven open en gaan naar het buurvak. Met een kluis komen tabbladen en
vakken bij de volgende start terug **zonder** te verbinden: klik **Verbinden**.

### Toetsen en muis

| | Xshell | MobaXterm | PuTTY | Linux |
|---|---|---|---|---|
| Selecteren kopieert direct | nee | ja | ja | nee |
| Rechterknop | menu Kopiëren/Plakken | plakt | plakt | menu Kopiëren/Plakken |
| Middelste knop | - | - | - | plakt het klembord |

Zonder keuze geldt het gedrag van MobaXterm. In elk profiel:

| Toetsen | Actie |
|---|---|
| Ctrl+Shift+C / Ctrl+Shift+V | kopiëren / plakken |
| Ctrl+C, Ctrl+V | gaan naar het apparaat |
| Ctrl+Shift+F | zoeken in scherm en terugscrollbuffer (**Ouder**, **Nieuwer**) |
| Ctrl+Shift+L | regelpaneel openen of sluiten |
| Ctrl+Tab, Ctrl+Shift+Tab | volgend, vorig tabblad |
| Ctrl+Shift+W | tabblad sluiten (of een leeg vak) |
| Shift+PageUp, Shift+PageDown | scrollen (10.000 regels worden bewaard) |

### Meerdere regels plakken

Plak je meer dan één regel, of één regel die op een regeleinde eindigt en dus
meteen zou worden uitgevoerd, dan verschijnt **De geplakte tekst sturen?** met de
tekst: **Annuleren**, **Plakken** (alles ineens) of **Regel voor regel**.

### Regel voor regel versturen

Het regelpaneel stuurt een blok regel voor regel en wacht op de prompt van het
apparaat voor de volgende (hooguit 30 seconden). Kies het soort apparaat (Huawei,
H3C, Cisco, Juniper, Linux, Overig) of vink **Vaste vertraging** aan. **Alles
versturen** start; **Pauze**, **Hervatten** en **Stoppen** sturen bij. Het stopt
vanzelf bij een foutregel, bij een vraag zoals `[Y/N]` of een
wachtwoordprompt, en als er geen prompt terugkomt. Door een paginastop
(`---- More ----`) bladert het zelf met de spatiebalk. **Alles versturen** stuurt elke
aangevinkte regel die nog niet verstuurd is, waar de cursor ook staat. **Enter** verstuurt één regel en haalt hem uit het blok, van boven of vanaf waar je
klikte; **Shift+Enter** begint een nieuwe regel. Ctrl+Enter
verstuurt één regel, ook een al verstuurde; klik in de tekst om te kiezen welke.
Een regel geldt als verstuurd tot je hem wijzigt of het blok opnieuw plakt.

Voor elke regel staat een vinkje. Uitgevinkte regels worden overgeslagen, ook
door de sessies die meedoen met multi-send. Ook zo'n sessie krijgt een regel
niet twee keer. Je opent het paneel met **Regel voor
regel** in de werkbalk of met Ctrl+Shift+L.

Onder de terminals staan je bewaarde commando's als knop: zo'n knop vult het
regelpaneel, dus er gaat niets naar een host voordat jij het verstuurt. De balk
onderaan stuurt bij Enter één regel naar het huidige tabblad en de aangevinkte.

### Multi-send

Bij meer dan één tabblad heeft elk tabblad een vinkje. Wat je typt of plakt in een
aangevinkt tabblad gaat ook naar de andere aangevinkte; een balk bovenaan noemt
ze. Zit er een productiehost bij, dan wordt eerst gevraagd (**Naar deze hosts
sturen**). **Multi-send uit** beëindigt het, **Alles stoppen** stopt lopende
blokken.

### Bewaarde commando's

**Extra, Commando's**: geef een naam en een commando en klik
**Toevoegen**. Velden als `{{naam}}` worden gevraagd. Een gekozen commando komt in
het regelpaneel; er wordt niets verstuurd tot je dat zelf doet. Onder **Gedeelde
commando's** lees je een [commandobestand](shared-lists.md#shared-commands) en
accepteer je de commando's.

### Commando-aliassen

Eén manier van typen voor meerdere merken. **Extra, Commando-aliassen**:
vink **Aliassen vervangen bij Enter** aan (standaard uit). Elke alias heeft een
commando per apparaattype; de startset bevat alleen-lezen `show`-commando's zoals
`sh ip route`, dat `display ip routing-table` wordt op Huawei en H3C, `show route`
op Juniper en `show ip route` op Cisco. Je kunt ze wijzigen, toevoegen en
verwijderen, of **Startset herstellen**. Ze staan in de kluis; gedeelde lijsten
kunnen ze niet toevoegen.

Het apparaattype is hetzelfde als voor regel voor regel versturen (tag of
profiel). Bij Enter wist het programma wat je typte en stuurt het commando; het
apparaat laat dat zien. Dat gebeurt alleen als de regel op het scherm precies de
commandoprompt met daarachter de alias is, en je precies dat getypt hebt. Anders
gaat de regel zoals je hem typte: bij een onbekend type of een leeg veld, als de
echo er nog niet is, bij een wachtwoord- of ja/nee-vraag, in een pager of een
schermvullend programma, en na pijltjes, historie of aanvullen met Tab. Regels
die een voor een verstuurd worden, worden ook vertaald, maar niet als meerdere
sessies ze krijgen. Bij multi-send krijgt elke sessie het commando voor haar
eigen type, of, als er een niet veilig vertaald kan worden, geen enkele.

Juniper vult woorden aan bij een spatie, waardoor de regel niet meer is wat je
typte en er niets vervangen wordt. `set cli complete-on-space off` op het apparaat
zet dat voor de sessie uit.

## Bestanden (SFTP)

Klik bij een open SSH-sessie op **Bestanden**. Met **Omhoog**, **Thuismap**,
**Vernieuwen** en **Map openen** blader je. **Downloaden** zet het gekozen bestand
in de map bij **Downloaden naar map**; **Uploaden** stuurt het **Te uploaden
bestand**, of sleep bestanden op het programma (op een productiehost wordt dat
eerst gevraagd). Is de kluis open, dan staan gevraagde uploads, downloads,
verwijderingen en naamswijzigingen met de bestandsnaam in het logboek. Geef volledige paden.
**Hernoemen** en **Verwijderen** werken op de server; verwijderen vraagt eerst en
kan alleen bij lege mappen. Mappen worden niet overgezet. Vervangen van een
bestaand bestand wordt eerst gevraagd.

## Tunnels en X11

Klik bij een open SSH-sessie op **Tunnels**. Daar staan de regels `LocalForward`,
`RemoteForward` en `DynamicForward` die je SSH-configuratie voor deze host heeft;
het programma heeft geen formulier om er een toe te voegen.

```
Host switch1
    LocalForward 8443 web.example.com:443
    DynamicForward 1080
```

Geen ervan start vanzelf: klik **Tunnel starten**, en **Tunnel stoppen** om te
stoppen. Een doorsturing die anderen dan deze computer (of de server) kunnen
bereiken is gemarkeerd en vraagt eerst (**Voor anderen openzetten**). Een
SOCKS-proxy luistert alleen op deze computer. Een lopende tunnel staat als
`[tunnel]` of `[open tunnel]` achter de titel van het tabblad. Tunnels eindigen
met de sessie.

X11-doorsturing staat uit. **Opnieuw verbinden met X11...** en **Verbinden met
X11** beëindigen de lopende shell van het tabblad en starten een nieuwe met
X11; het tabblad toont `[X11]`. Het is vertrouwde doorsturing, zoals `ssh -Y`:
programma's op de server kunnen je scherm, toetsenbord en klembord lezen.

Er wordt geen X-server meegeleverd. Op Linux gebruikt het programma die van je
bureaublad, genoemd in `DISPLAY`. Op Windows kun je er optioneel zelf een
installeren (zoals VcXsrv of Xming); zonder `DISPLAY` kijkt het programma dan op
`localhost:0`. Luistert daar niets, dan meldt het tabblad dat er geen X-server
is gevonden. Dit is niet op een echte Windows geprobeerd.

## Telnet en serieel

Typ in het veld `gebruiker@host`:

- `serial:/dev/ttyUSB0@115200` of `serial:COM3` (zonder snelheid 9600), of open
  **Seriële poort**, kies de snelheid, klik **Poorten zoeken** en klik op een
  poort. Een serieel tabblad heeft een knop **Break**.
- `telnet://host` of `telnet://host:2323`. Telnet is niet versleuteld en vraagt
  eerst een uitzondering.

## VNC

Klik met rechts op een host en kies **VNC-scherm (via SSH)**, of typ
`vnc://gebruiker@host:5901`. Het programma logt in met SSH en bereikt de
VNC-server op die computer zelf (zonder poort 5900). `vnc+direct://host` gaat
rechtstreeks over het netwerk, **niet versleuteld**. Daarvoor is eerst een
uitzondering nodig, net als voor telnet, en daarna vraagt het om bevestiging
(**Onversleuteld verbinden**). Vraagt de VNC-server een VNC-wachtwoord, dan is een
uitzondering nodig onder **Uitzonderingen voor VNC-wachtwoorden**; dat schema is
zwak. **Mijn klembord sturen** en **Klembord van de server kopiëren** verplaatsen
tekst, alleen als je erop klikt.

## De kluis

**Extra, Kluis** bevat:

- **Sleutels.** Geef een **Naam**, kies Ed25519, ECDSA P-256 of P-384 en klik
  **Maken**; of geef het pad van een privésleutelbestand (OpenSSH of PuTTY
  `.ppk`) en klik **Importeren**. **Publieke sleutel kopiëren** geeft wat je op het
  apparaat zet. In het hostveld noem je hosts waarvoor de sleutel als eerste wordt
  geprobeerd.
- **Wachtwoorden**, per hostpatroon en gebruiker.
- **Hoofdwachtwoord**: vul **Huidig wachtwoord of herstelcode** in, typ het
  nieuwe twee keer en klik **Hoofdwachtwoord wijzigen**. Een kluis met een
  herstelcode krijgt een nieuwe, die één keer wordt getoond; de oude werkt niet
  meer.
- **Sleutelbestand** als tweede factor: geef een pad op een andere schijf, klik
  **Daar een sleutelbestand maken** en stel dan het wachtwoord in terwijl dat pad
  nog is ingevuld. Vanaf dan zijn beide nodig.
- **Nieuwe herstelcode**: vul eerst het huidige wachtwoord in. De code wordt
  één keer getoond. Schrijf hem op; hij opent de kluis in het wachtwoordveld,
  zonder wachtwoord of sleutelbestand.
- **Back-up maken** schrijft een versleutelde kopie. Terugzetten: typ op het
  startscherm het wachtwoord van de back-up, open **Back-up terugzetten**, geef
  het bestand en klik **Terugzetten**.
- **Nu vergrendelen**, en **Logboek**, **Exporteren** (leesbare tekst, niet
  versleuteld).

De kluis vergrendelt zichzelf na 15 minuten zonder toetsen of muis, en nadat de
computer heeft geslapen: na de slaapstand vergrendelt hij binnen enkele seconden
na het ontwaken, niet voor het slapen. Hij vergrendelt ook binnen enkele
seconden nadat je het scherm vergrendelt. Op Linux zijn daarvoor `loginctl` en
een bureaublad nodig dat de vergrendeling daar meldt; op Windows vraagt het
programma aan `tasklist` of het vergrendelscherm er staat, dus waar dat niet mag
wordt de vergrendeling niet opgemerkt. Open sessies lopen door.

Hostpatronen scheid je met spaties of komma's; `*` en `?` passen, `!` sluit uit,
`tag:patroon` kijkt naar de tag. Ze worden vergeleken met de host waarmee
verbonden wordt: bij een geïmporteerde of uit een lijst komende host is dat het
**adres**, niet de naam in de lijst.

### Oude algoritmes en telnet

Oude SSH-algoritmes en telnet werken alleen met een uitzondering: geef onder
**Uitzonderingen voor oude algoritmes** de hosts, een reden en een laatste dag
(`JJJJ-MM-DD`) en klik **Toevoegen**. Zie [SSH algorithms](ssh-algorithms.md)
(Engels).

Met een open kluis staat er onder de terminal ook een knop **Toestaan met een
uitzondering…**. De host is al ingevuld, de einddatum staat op een half jaar en
je geeft zelf de reden. **Toevoegen en opnieuw verbinden** bewaart de
uitzondering, schrijft haar in het logboek en verbindt opnieuw.
Zo'n uitzondering staat alleen de algoritmes toe waarvoor ze werd aangeboden, en
geen telnet.

## Sessielogs

Een nieuwe kluis legt elke sessie vast (`*`). **Extra, Sessielogs**: maak de
hostpatronen smaller of het veld leeg om te stoppen, en kies **Dagen bewaren**
(standaard 90). De logs staan versleuteld in `data`;
**Exporteren** schrijft er een als leesbare tekst in de map `data`. Het geldt voor
sessies die je na het instellen opent.

## Gedeelde hostlijsten

**Extra, Gedeelde lijst…**: geef het pad van het lijstbestand of de map en
klik **Ophalen**. Niets wordt overgenomen tot je per wijziging **Accepteren** of
**Weigeren** kiest (of **Alles zonder waarschuwing accepteren**) en op
**Toepassen** klikt. Het programma leest het bestand alleen; er is geen scherm
om te publiceren, dus wijzig het met een teksteditor. Je kunt meerdere lijsten
hebben, uit bestanden, van servers en uit git: elke toegepaste lijst blijft in dit
venster staan, met een eigen **Map in de hostlijst** en een knop om hem te
vergeten. Formaat:
[shared host lists](shared-lists.md) (Engels).

### Van een server

Geef in hetzelfde veld het adres van het lijstbestand:

- `sftp://gebruiker@example.com/srv/lijsten/hosts.toml`, met `:2222` achter de
  server voor een andere poort. Het logt in zoals een tabblad, maar er wordt
  niets gevraagd: verbind eerst één keer met de server om de hostsleutel te
  onthouden, en gebruik een sleutel of de SSH-agent.
- `https://gebruiker@example.com/dav/hosts.toml` voor een webserver of
  WebDAV-share. Met een gebruiker verschijnt een veld **Wachtwoord**; het
  wachtwoord staat in de kluis en gaat alleen naar dat adres. Het certificaat
  moet geldig zijn voor deze computer, en doorverwijzingen worden niet gevolgd.

Alleen een `hosts.toml` kan zo worden opgehaald. Een lijst van MobaXterm, PuTTY
of Xshell neem je eenmalig over met **Hosts importeren**.

### Uit een git-repository

Alleen in de volledige download; de basisversie meldt
**Dit is de basisversie; git zit in de volledige download.** Het gebruikt de git die op je computer
staat, alleen over SSH. Geef in hetzelfde veld
`gebruiker@example.com:team/lists.git` of
`ssh://gebruiker@example.com:2222/srv/lists.git`, met `#branch` erachter voor een
andere branch. De lijst is `hosts.toml` bovenin de repository. De kluis
vergrendelen, **Alles wissen** of het venster sluiten stopt een ophaalactie die
nog loopt.

Tijdens het ophalen wordt niets gevraagd. Verbind daarom eerst één keer in een
tabblad met de server en klik **Vertrouwen en onthouden** (een git-server
weigert daarna de shell; dat hoort zo), tenzij de sleutel al in `known_hosts`
staat. Je hebt ook een sleutel nodig die zonder typen werkt: uit de kluis, de
SSH-agent, of een sleutelbestand zonder wachtwoordzin.

## NetBox

**Extra, NetBox**: vul **Adres** (`https://netbox.example.com`),
**API-token** (alleen lezen is genoeg) en eventueel **Extra CA-bestand** in; klik
**Opslaan**, dan **Ophalen**, en accepteer de wijzigingen zoals bij een gedeelde
lijst. Devices en virtuele machines met een primair IP-adres worden aangeboden.
NetBox wordt alleen gelezen, alleen als je erom vraagt. Geaccepteerde hosts werken
ook zonder netwerk.

Met **Nog een NetBox** koppel je nog een server, elk met een eigen adres, token,
selectie en geaccepteerde lijst. **Map in de hostlijst** bepaalt waar zijn hosts
staan; leeg is dat `netbox`. Klik bovenin het venster op een server om die te
wijzigen of te vergeten.

### Kiezen wat wordt geïmporteerd

Na **Ophalen** zegt het venster hoeveel hosts geselecteerd zijn. Open
**Selectie** om dat te beperken; er wordt niet opnieuw opgehaald en in de
hostlijst verandert niets tot je de wijzigingen accepteert.

- Kies een soort: **Sitegroep**, **Rol**, **Regio**, **Site**, **NetBox-tag** of
  **Fabrikant**. Bij elke waarde staat hoeveel hosts die hebben.
- Vink een waarde aan om alleen die te importeren; **Weglaten** haalt haar weg
  en gaat altijd voor. Met vinkjes in meer soorten moet een host in elk van die
  soorten passen; binnen een soort is één vinkje genoeg. Een waarde neemt haar
  subgroepen of subregio's niet mee.
- **Alleen sites met een apparaat met de naam** neemt patronen met `*` en `?`,
  gescheiden door komma's of spaties, zoals `*-core*, *-ups*`: alles op een site
  met een apparaat dat bij een ervan past. Hoofdletters maken niet uit. Ook dit
  moet samen met de vinkjes kloppen.
- Niets aangevinkt en geen patroon: alles.

De selectie wordt met de NetBox-instellingen in de kluis bewaard. Een host die je
eerder accepteerde en er nu buiten valt, wordt als verwijdering aangeboden, en
het venster zegt hoeveel van de verwijderingen van die soort zijn.

In de hostlijst staan NetBox-hosts onder hun sitegroep en dan hun site. Beginnen
de apparaatnamen van een site hetzelfde, dan staat dat begin naast de sitenaam:
`101 (ex.abc)` voor `ex.abc.er1` en `ex.abc.ups1`. Een apparaat van Huawei, H3C,
Cisco of Juniper krijgt dat apparaattype (voor regel voor regel plakken en
commando-aliassen), tenzij een tag of profiel iets anders zegt.

## Updates

**Updates** (onder Help en op het startscherm) is bedoeld om naar een
nieuwere uitgave te zoeken (**Controleer op updates**) of een gedownloade te
lezen (**Bijwerken uit deze map**), en die pas te installeren nadat je op
**Versie installeren** klikt. **Het werkt nog niet:** er is geen releasesleutel,
dus elke bouw meldt dat hij er geen heeft en kan niets controleren of
installeren. Voor een nieuwere versie bouw je opnieuw. Zie
[releases](releasing.md) (Engels) voor hoe het bedoeld is.

## Alles wissen

**Alles wissen** (onder Help en op het startscherm) vernietigt de kluis,
de gegevens van het programma en het programma zelf, nadat je
`alles vernietigen` hebt getypt. Vanaf de opdrachtregel: `ssh-manager --destroy`.
Lees de grenzen die dat scherm noemt.

Het auditlogboek gaat mee. Met een open kluis (of na het overzicht) kun je het
in dit venster eerst opslaan in een bestand buiten de datamap.

## Wat alleen in de volledige download zit

- **VNC** (`vnc://host`) en **extern bureaublad** (`rdp://host`).
- **Git** als bron van een gedeelde lijst; dat gebruikt de git die op de computer
  staat.

De basisversie meldt dit als je er een probeert. Niet in deze versie: publiceren
naar gedeelde lijsten, en een X-server. Bijwerken wacht op de releasesleutel.

## Wat niet getest is

- **Echte apparaten.** De SSH-algoritmes, prompts en fouten bij regel voor regel,
  telnet, serieel en de knop Break zijn niet tegen echte apparatuur
  gecontroleerd.
- **VNC en extern bureaublad** zijn niet tegen echte servers geprobeerd, alleen
  tegen testservers. Extern bureaublad niet tegen een echte Windows-server.
- **Tunnels, X11, git en updates** zijn alleen in automatische tests geprobeerd,
  niet in dagelijks gebruik: X11 niet met verschillende bureaubladen, git niet
  tegen hostingdiensten, updates nooit met een echte uitgave. Vergrendelen met
  het scherm is niet met de schermvergrendeling van echte bureaubladen
  geprobeerd.
- **Windows.** De automatische tests draaien op Windows; het programma is niet met
  de hand op een Windows-computer geprobeerd zoals een gebruiker dat doet,
  waaronder seriële poorten, de SSH-agent, Pageant, PuTTY uit het register lezen
  en het wissen van het programma zelf.
- Importeren uit andere programma's en NetBox is met voorbeeldgegevens getest,
  niet met elke versie van die producten.
