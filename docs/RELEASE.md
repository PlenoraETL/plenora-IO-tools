# Rilascio dal tag

## Passi del titolare

Preparare e committare la versione del workspace e il changelog. Su un albero
pulito, creare il tag `v<versione>` sul commit scelto e spingerlo. Tag e basta:
non servono candidate congelate, registri di autorizzazione o rimisure manuali.
Il workflow `release.yml` costruisce e pubblica gli artefatti di quel run.

## Cosa verifica il run

- Identità: tag risolto sul checkout, versione uguale a `Cargo.toml`, albero pulito.
- CI: richiama `ci.yml` sullo SHA del tag, con i job qualifica, windows e gdal.
- Controlli pesanti: richiama **tutto** `notturno.yml` sullo stesso SHA, compresa
  l'esplorazione fuzz, il replay dei semi sotto ASan, coverage, supply-chain,
  politica delle dipendenze e matrice GDAL.
- Artefatti: distribuzione Linux/Windows, wheel abi3 e prove runtime abi3.
- Pubblicazione: parte solo dopo il successo di tutti questi job; carica i byte
  prodotti nel run, comprese le wheel abi3, in una GitHub Release per il tag.

La decisione del titolare ammette un notturno verde su un antenato del tag non
più vecchio di sette giorni. L'implementazione sceglie l'altra via autorizzata:
eseguirlo nel run stesso. Non cerca run storici e non ha un fallback che accetti
un controllo saltato o fallito. Il fuzz settimanale copre il perimetro con
ritardo massimo di sette giorni; al rilascio questa scelta lo riesegue sul tag.
ASan copre il codice strumentato: non trasforma la GDAL C della distribuzione
in una libreria strumentata.

`distribuzione.yml` resta richiamabile manualmente per costruire e ispezionare
una candidate prima del tag (`canale: candidate`, versione e SHA espliciti).
È un canale di packaging, senza congelamento né autorizzazione separata.
Il wrapper `release-qualification.yml` è ritirato: CI e notturno hanno già
interfacce `workflow_call` e il notturno conserva il dispatch manuale.

## Come leggere un rosso

Aprire il primo job fallito e il passo che ha restituito l'errore. Un rosso
in identità indica tag/versione/checkout incoerenti o albero sporco; in CI un
controllo del prodotto; nel notturno una prova pesante o una dipendenza; nella
costruzione un problema di packaging o runtime. I log distinguono guasti di
prodotto da runner, rete e toolchain. Correggere la causa; ripetere i job
falliti solo per un problema transitorio. Se cambia il codice serve il commit
corretto e il tag scelto dal titolare: una corsa verde di un altro commit non
sostituisce la CI richiesta. Una release già esistente fa fallire la creazione:
non viene sovrascritta implicitamente.

I rinvii di profondità fuzz e confine ASan, con ragioni e impronte, restano
documenti nei registri `assurance/registries/profondita-fuzz-*.json`; le campagne già
eseguite restano in `assurance/evidence/` e `assurance/campagne-copertura.json`.
Non sono un'autorizzazione né un obbligo di rimisura sul tag. `prove-release.json`
resta la policy dei semi e del corpus consumata dal replay settimanale.
Il checkpoint manuale S9 e ritirato; il comando locale e `python scripts/qualifica.py --solo-verifica`.

## Uso degli artefatti

#### Installazione, aggiornamento, rollback e recovery

Gli archivi sono installazioni **affiancate**, non aggiornamenti in-place. La
directory estratta è immutabile: modificarne un file invalida manifesto,
checksum e qualifica.

**Installazione.** Scaricare insieme archivio, file `.sha256` e provenance;
verificare il checksum prima di estrarre. Su Linux, dalla directory che contiene
entrambi, usare `sha256sum -c <file>.sha256`. Su Windows confrontare il valore
nel sidecar con `(Get-FileHash -Algorithm SHA256 <file>).Hash.ToLowerInvariant()`:
stampare l'hash senza confrontarlo non è una verifica. Estrarre in una directory
temporanea sullo stesso filesystem della destinazione e verificare i digest:

```sh
python3 scripts/check-digest-manifesto.py --albero <directory-estratta>
```

Controllare che `MANIFEST.json` riporti versione, piattaforma, profilo e canale
attesi. Eseguire `<directory-estratta>/bin/plenora-io[.exe] --version` e `catalog`;
per una candidate usare inoltre i referti dello smoke prodotto dal workflow,
non sostituirli con una prova nell'albero sorgente. Solo dopo queste verifiche
rinominare la directory temporanea col nome definitivo. Non estrarre mai sopra
una versione già presente.

Su Windows controllare che `MANIFEST.json` dichiari
`firma.stato: non_richiesta`. L'assenza di Authenticode è intenzionale; chi
opera sotto una policy che ammette soltanto editori firmati deve distribuire il
binario attraverso un canale aziendale approvato oppure non installarlo.

**Attivazione e aggiornamento.** Il programma non installa un servizio e non
gestisce un collegamento `current`: il supervisore del deployment deve puntare
al percorso assoluto del binario scelto. Per aggiornare, installare la nuova
versione affiancata, verificarla, fermare le nuove invocazioni, cambiare quel
solo percorso e riavviare. Conservare la directory precedente fino alla fine
della finestra di osservazione. Profilo e versione sono parte dell'identità:
passare da `base` a `filegdb` non è una sostituzione trasparente.

**Rollback.** Fermare le nuove invocazioni, ripristinare nel supervisore il
percorso assoluto della directory precedente, riavviare e ripetere `--version`
e `catalog`. Non copiare file dalla nuova installazione nella vecchia e non
riusare il runtime GDAL di un'altra versione. La CLI è stateless: il rollback
del binario non migra né ripara gli output già pubblicati.

**Recovery dei dati.** Una busta con `remote_effect: none` non ha lasciato una
destinazione visibile e il comando può essere ripetuto dopo aver corretto la
causa. Con `remote_effect: partial` e `retry: requires_recovery` non rilanciare
alla cieca: isolare la destinazione, inventariare i companion già visibili e
applicare la procedura Shapefile di `docs/PRODUCT.md` prima di ritentare. Dopo
un kill forzato vale la stessa cautela, perché non esiste una busta che possa
certificare lo stato. Gli spool non richiedono pulizia: sono file senza nome;
lo staging ordinario viene rimosso al rientro cooperativo, ma non va assunto
dopo la terminazione forzata.


### 6. Decisione finale di rilascio

La decisione operativa è il push del tag del titolare. La pubblicazione
automatica è subordinata esclusivamente ai controlli descritti sopra.
Per uso e migrazione vedere [INSTALL](INSTALL.md) e [PRODUCT](PRODUCT.md).

## Verifica dei gate dalla 11.1.0

La release usa `scripts/qualifica.py --solo-verifica`, come la CI. Le suite
Rust/SDK non cambiano; gli artefatti distribuiti conservano verifica di digest,
licenze, SBOM, firme, ABI e prove sui pacchetti installati.

Ogni proprieta aggiuntiva deve avere la riga che fa rosso descritta in
ENGINEERING, oppure appartenere alle classi escluse. I registri dei test e i
runner del checkpoint S9 sono ritirati. I rinvii ambientali sono espliciti e
non valgono come prove verdi al tag; la decisione di rilascio resta del titolare.

## Costruzione riproducibile

La distribuzione costruisce due volte e pretende gli stessi byte: il pacchetto
Python (wheel e sdist, `verifica-riproducibilita-python.sh`) e, dal 04/12/2026,
l'artefatto nativo Linux di ogni profilo (binario, runtime GDAL fissato,
licenze e manifesto nel tar.gz), la seconda volta da una directory di build
vuota; la seconda costruzione gira nella prova a secco (`workflow_dispatch`),
sul tag si costruisce una volta (regola del 05/12). L'archivio dipende solo dall'albero: voci ordinate, `mtime` 0 nelle
voci e nell'intestazione gzip, proprietario 0, modi 0o755/0o644
(`distribuzione.scrivi_tar_gz_riproducibile`, la stessa regola del pacchetto
Python). L'artefatto Windows resta costruito una volta su un runner la cui
immagine non e' fissata: attestato, non dichiarato riproducibile. Regola di
famiglia, riferimento rest.

## Prova a secco del rilascio

`Rilascio dal tag` parte anche a mano (`workflow_dispatch`, dal ramo scelto):
stessi job di identita', CI, controlli e costruzione, con la versione del
workspace al posto del tag. Sul dispatch non si attesta e non si pubblica:
gli asset composti restano nell'artefatto `prova-a-secco-<versione>` del run.
E' il modo di provare il percorso di rilascio prima di spingere il tag; un
rosso qui e' un difetto del processo trovato senza bruciare un tag.
