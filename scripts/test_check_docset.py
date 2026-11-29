"""Sonde del gate del docset.

Il gate ha sette doveri, e ciascuno puo' fallire in un modo diverso. Quello che
queste sonde fissano non e' che il docset attuale passi — lo si vede eseguendo
il gate — ma che **ogni controllo diventi rosso quando deve**.

L'eccezione piu' delicata e' che il gate stesso legge i documenti: li verifica,
non ne dipende. La sonda la fissa, cosi' estenderla ad altri script richiede di
scriverlo.

# Le sonde del perimetro non toccano questo repository

Provare che gli untracked entrino nel perimetro richiede un file untracked. Un
file creato qui dentro cambierebbe l'impronta dell'albero mentre il checkpoint
la sta misurando, e un checkpoint che si guasta da solo non e' una misura.
Le sonde costruiscono percio' un repository vero in una directory temporanea e
vi puntano `ROOT`: e' Git a rispondere, sul suo stesso comportamento, senza che
nulla appaia accanto ai sorgenti.
"""

from __future__ import annotations

try:
    from . import strict_json
except ImportError:
    import strict_json

import pathlib
import subprocess
import tempfile
import re
import unittest
from unittest import mock

from scripts import check_docset as gate




class RepositoryFinto:
    """Un repository Git vero, usa e getta."""

    def __enter__(self) -> "RepositoryFinto":
        self._directory = tempfile.TemporaryDirectory()
        self.radice = pathlib.Path(self._directory.name)
        for comando in (
            ["git", "init", "-q"],
            ["git", "config", "user.email", "sonda@esempio"],
            ["git", "config", "user.name", "sonda"],
        ):
            subprocess.run(comando, cwd=self.radice, check=True)
        (self.radice / "scripts").mkdir()
        (self.radice / "docs").mkdir()
        return self

    def __exit__(self, *_: object) -> None:
        self._directory.cleanup()

    def committa(self, relativo: str, contenuto: str) -> None:
        (self.radice / relativo).write_text(contenuto, encoding="utf-8")
        subprocess.run(["git", "add", relativo], cwd=self.radice, check=True)
        subprocess.run(["git", "commit", "-qm", relativo], cwd=self.radice, check=True)

    def scrivi(self, relativo: str, contenuto: str) -> None:
        percorso = self.radice / relativo
        percorso.parent.mkdir(parents=True, exist_ok=True)
        percorso.write_text(contenuto, encoding="utf-8")


class SondePerimetro(unittest.TestCase):
    def test_l_allowlist_ha_venti_voci(self) -> None:
        """Il conteggio e' la difesa: l'allowlist si allarga per decisione.

        Cinque canonici e sette operativi. Sono cresciuti due volte il
        2026-09-04: con il terzo fork governato, che ridistribuisce anche un
        CHANGELOG e la propria licenza in Markdown -- contenuto di terzi, la cui
        integrita' la verifica il gate del fork sull'albero intero e non questo
        -- e con il README dell'SDK Python, che `pyproject.toml` dichiara
        `readme` e che finisce nei metadati del pacchetto: la stessa convenzione
        di percorso dei manifesti Cargo.

        Il 2026-09-05 e' cresciuto il lato **canonico**, che fino ad allora non
        si era mai mosso: `docs/INSTALL.md` risponde alla domanda di chi riceve
        il prodotto -- che cosa scarico, come verifico che sia arrivato intero,
        che cosa riscrivo passando dalla 1.x -- e gli altri quattro rispondono
        a domande di chi ci lavora. Che questa sonda sia diventata rossa e'
        precisamente il suo mestiere: un quinto documento canonico e' una
        decisione, e passa di qui.

        Il sesto e' `docs/PIANO-4.0.0.md`, ed e' il primo che non descrive il
        prodotto: descrive lo **scostamento** fra il prodotto e i contratti
        pubblici di `plenora-contracts`, e l'ordine in cui chiuderlo. Nessuno
        dei cinque poteva ospitarlo -- RELEASE porta lo stato **generato** e non
        si scrive a mano, ENGINEERING dice come siamo fatti e non dove andiamo --
        e la sola alternativa sarebbe stata tenerlo fuori dal repository, cioe'
        in un posto che nessun gate presidia.

        A differenza degli altri cinque ha una **scadenza**: quando la 4.0.0 e'
        qualificata, il piano ha finito il proprio lavoro ed esce dall'allowlist.
        Un documento che resta dopo aver smesso di servire e' esattamente cio'
        che questo gate esiste per impedire, e vale anche per questo.

        Il 2026-09-15, pubblicata la 4.0.0, sono entrati il settimo e l'ottavo.
        `docs/PIANO-4.1.0.md` ha lo stesso ruolo del sesto e la stessa scadenza.
        `docs/CENSIMENTO-LIBRERIE-2026-09-15.md` e' il primo canonico che non
        descrive ne' il prodotto ne' la direzione: descrive il **grafo delle
        dipendenze in un giorno preciso**, e la data sta nel nome perche' un
        documento canonico senza data invita a leggerlo come stato corrente.

        Il sesto **non** e' uscito con la qualifica della 4.0.0, contro la
        scadenza scritta qui sopra: le due deviazioni registrate in
        `contracts/adozione-4.0.0.json` indicano le sue righe B10 e B12c come
        luogo di tracciamento, e cancellarlo romperebbe i riferimenti di due
        deviazioni aperte. La scadenza si e' spostata a quando quelle si
        chiudono. Vale la pena averlo scoperto qui: una scadenza scritta in un
        documento si riconcilia, non si esegue.

        Il 2026-09-16 e' entrato l'ottavo **operativo**, e appartiene a una
        famiglia nuova: `upstream/arrow-rs-byte-stream-split/SEGNALAZIONE.md`
        non descrive il nostro prodotto, e' il testo di una segnalazione a un
        progetto di terzi. Vive accanto al caso minimo perche' i due si leggono
        insieme -- il documento cita l'output che il programma stampa -- e
        tenerlo fuori dal repository lo lascerebbe dove nessun gate presiede.
        Come il piano, ha una scadenza: quando la segnalazione e' inviata e la
        issue registrata, resta finche' upstream non ha risposto.

        Con la 4.2.0 entrano tre operativi della stessa famiglia dei fork: i
        Markdown del pacchetto `parquet`, vendorizzato intero come nella base
        di plenora-data-tools e verificato da `check_parquet_fork.py`.

        Con l'adozione del catalogo io-tools v3 (2026-10-18) entra il
        dodicesimo operativo: `contracts/copie-dal-pin/io-tools-v3.md`, la
        copia verbatim del profilo dal pin di plenora-contracts -- il primo
        profilo che il pin pubblica in Markdown. L'integrita' e' del digest
        sha256 in `provenienza.json`, come per le altre copie dal pin.

        Con la 8.0.0 entra il nono canonico, `CHANGELOG.md`: le note di
        migrazione e i nuovi rifiuti della major, per decisione del titolare
        (12/11/2026).
        """
        self.assertEqual(len(gate.AMMESSI), 21)
        self.assertEqual(len(gate.CANONICI), 9)
        self.assertEqual(len(gate.OPERATIVI), 12)

    def test_un_nome_vivo_altrove_non_va_al_bando(self) -> None:
        """Il falso positivo che l'SDK ha rivelato.

        `_nomi_eliminati` confronta **nomi base** con **percorsi** ammessi, e i
        due non si incontrano mai: un `README.md` sparito da una sottodirectory
        metteva al bando il nome, e con esso ogni `readme = "README.md"` fuori
        da `vendor/` -- cioe' il modo in cui un manifesto Python o Cargo
        dichiara il proprio. E' lo stesso riguardo che le cartelle avevano gia'
        e ai nomi non era stato dato.
        """
        eliminati = gate._nomi_eliminati()
        for vivo in {"README.md", "CHANGELOG.md", "LICENSE.md"}:
            with self.subTest(nome=vivo):
                self.assertNotIn(re.escape(vivo), eliminati)

    def test_i_nomi_davvero_spariti_restano_al_bando(self) -> None:
        """La controprova: senza, «nessun falso positivo» sarebbe vero anche di
        un elenco vuoto."""
        eliminati = gate._nomi_eliminati()
        self.assertIn(re.escape("TRACEABILITY.md"), eliminati)
        self.assertIn(re.escape("IMPLEMENTATION_STATUS.md"), eliminati)

    def test_ogni_file_operativo_dichiara_la_propria_ragione(self) -> None:
        """Un'eccezione senza ragione e' un'eccezione permanente senza dirlo."""
        for percorso, ragione in gate.OPERATIVI.items():
            self.assertTrue(ragione.strip(), percorso)

    def test_i_canonici_e_gli_operativi_non_si_sovrappongono(self) -> None:
        self.assertEqual(set(gate.CANONICI) & set(gate.OPERATIVI), set())


class SondeUntracked(unittest.TestCase):
    """Il perimetro e' tracciati **unione** untracked non ignorati.

    La finestra che questo chiude si apriva esattamente dove serviva chiuderla:
    un nuovo lettore di Markdown, o un nuovo documento, e' untracked fino al
    primo `git add`, e chi lo scrive lancia il livello 1 **prima** di
    committare. Il gate sarebbe stato verde nel momento in cui l'errore era
    presente sul disco.
    """

    def test_un_lettore_non_tracciato_di_release_md_e_rosso(self) -> None:
        """La sonda che il perimetro esteso esiste per superare."""
        with RepositoryFinto() as finto:
            radice = finto.radice
            finto.scrivi(
                "scripts/lettore_nuovo.py",
                'testo = open("docs/RELEASE.md").read()\n',
            )
            with mock.patch.object(gate, "ROOT", radice):
                errori = gate.nessun_markdown_come_database()
        self.assertTrue(
            any("scripts/lettore_nuovo.py" in e for e in errori),
            f"il lettore non tracciato non e' stato visto: {errori}",
        )

    def test_lo_stesso_lettore_tracciato_resta_rosso(self) -> None:
        """La controprova: l'estensione aggiunge casi, non ne sposta."""
        with RepositoryFinto() as finto:
            radice = finto.radice
            finto.committa(
                "scripts/lettore_committato.py",
                'testo = open("docs/RELEASE.md").read()\n',
            )
            with mock.patch.object(gate, "ROOT", radice):
                errori = gate.nessun_markdown_come_database()
        self.assertTrue(any("scripts/lettore_committato.py" in e for e in errori), errori)

    def test_un_lettore_ignorato_resta_fuori(self) -> None:
        """`target/` e le copie di lavoro non sono materiale del repository.

        Includerli renderebbe il gate dipendente da cio' che c'e' sulla
        macchina di chi lo lancia — un rosso che nessun altro riproduce.
        """
        with RepositoryFinto() as finto:
            radice = finto.radice
            finto.committa(".gitignore", "scripts/scarti/\n")
            finto.scrivi(
                "scripts/scarti/lettore_ignorato.py",
                'testo = open("docs/RELEASE.md").read()\n',
            )
            with mock.patch.object(gate, "ROOT", radice):
                errori = gate.nessun_markdown_come_database()
        self.assertEqual(errori, [], errori)

    def test_un_markdown_non_tracciato_fuori_allowlist_e_rosso(self) -> None:
        with RepositoryFinto() as finto:
            radice = finto.radice
            finto.scrivi("docs/APPUNTI.md", "# appunti\n")
            with mock.patch.object(gate, "ROOT", radice):
                errori = gate.allowlist()
        self.assertTrue(any("docs/APPUNTI.md" in e for e in errori), errori)

    def test_un_documento_cancellato_non_resta_nel_perimetro(self) -> None:
        with tempfile.TemporaryDirectory() as tmp:
            radice = pathlib.Path(tmp)
            with mock.patch.object(gate, "ROOT", radice), mock.patch.object(
                gate, "_elenco", side_effect=[["docs/APPUNTI.md"], []]
            ):
                self.assertEqual(gate.nel_perimetro("*.md"), [])

    def test_un_canonico_cancellato_resta_un_errore(self) -> None:
        with mock.patch.object(gate, "nel_perimetro", return_value=[]):
            self.assertTrue(any("README.md" in e for e in gate.allowlist()))

    def test_l_unione_non_ripete_un_file(self) -> None:
        with RepositoryFinto() as finto:
            radice = finto.radice
            finto.committa("scripts/uno.py", "pass\n")
            finto.scrivi("scripts/due.py", "pass\n")
            with mock.patch.object(gate, "ROOT", radice):
                visti = gate.nel_perimetro("scripts/*.py")
                soli_tracciati = gate.tracciati("scripts/*.py")
        self.assertEqual(visti, ["scripts/due.py", "scripts/uno.py"])
        self.assertEqual(soli_tracciati, ["scripts/uno.py"])


class SondeControlli(unittest.TestCase):
    """Ogni controllo, sul repository reale, e' verde."""

    def test_tutti_i_controlli_passano(self) -> None:
        for nome, controllo in gate.CONTROLLI:
            with self.subTest(controllo=nome):
                self.assertEqual(controllo(), [], nome)

    def test_un_runbook_senza_rollback_e_rosso(self) -> None:
        """Costruire un archivio non dice come tornare alla versione prima."""
        sorgente = (gate.ROOT / "docs" / "RELEASE.md").read_text(encoding="utf-8")
        mutato = sorgente.replace("**Rollback.**", "**Ritorno.**", 1)
        with tempfile.TemporaryDirectory() as temporanea:
            radice = pathlib.Path(temporanea)
            (radice / "docs").mkdir()
            (radice / "docs" / "RELEASE.md").write_text(mutato, encoding="utf-8")
            with mock.patch.object(gate, "ROOT", radice):
                errori = gate.runbook_operativo()
        self.assertTrue(any("**rollback.**" in errore for errore in errori), errori)

    def test_un_runbook_che_attiva_prima_di_verificare_e_rosso(self) -> None:
        sorgente = (gate.ROOT / "docs" / "RELEASE.md").read_text(encoding="utf-8")
        mutato = sorgente.replace(
            "verificare il checksum",
            "rinominare la directory e poi verificare il checksum",
            1,
        )
        with tempfile.TemporaryDirectory() as temporanea:
            radice = pathlib.Path(temporanea)
            (radice / "docs").mkdir()
            (radice / "docs" / "RELEASE.md").write_text(mutato, encoding="utf-8")
            with mock.patch.object(gate, "ROOT", radice):
                errori = gate.runbook_operativo()
        self.assertTrue(any("prima di verificare" in errore for errore in errori), errori)




class SondeEccezione(unittest.TestCase):
    def test_solo_il_gate_del_docset_puo_leggere_i_documenti(self) -> None:
        """L'eccezione e' ristretta a un file, e va tenuta tale.

        Il gate legge i documenti per **verificarli** — collegamenti, blocco
        generato, raggiungibilita' — che e' l'opposto di dipendere dalla prosa.
        Se domani un altro script leggesse un documento, quella sarebbe la
        dipendenza che la regola vieta.

        """
        self.assertEqual(
            gate.VALIDATORI,
            {"scripts/check_docset.py", "scripts/test_check_docset.py"},
            "l'eccezione si e' allargata oltre il validatore e la sua sonda",
        )

    def test_i_trascrittori_sono_un_insieme_a_parte(self) -> None:
        """Leggere per **verificare** e leggere per **copiare** sono due cose.

        Un unico insieme le avrebbe fuse in «script che possono leggere i
        documenti», che e' la regola che questo gate non vuole. Il costruttore
        del pacchetto Python mette il README nella descrizione dei metadati:
        nella convenzione dei pacchetti Python la descrizione lunga *e'* il
        README, e riscriverla a mano produrrebbe due testi destinati a
        divergere.
        """
        self.assertEqual(
            gate.TRASCRITTORI,
            {"scripts/costruisci-pacchetto-python.py"},
            "anche l'insieme dei trascrittori si allarga per decisione",
        )
        self.assertFalse(
            gate.VALIDATORI & gate.TRASCRITTORI,
            "uno script e' l'uno o l'altro: chi verifica non trascrive",
        )


    def test_i_validatori_esistono(self) -> None:
        for relativo in gate.VALIDATORI:
            self.assertTrue((gate.ROOT / relativo).is_file(), relativo)

    def test_un_lettore_qualunque_non_e_ammesso(self) -> None:
        """La sonda decisiva: l'eccezione e' un insieme chiuso.

        Se `VALIDATORI` fosse ignorato e il controllo passasse tutto, questa
        resterebbe verde soltanto perche' non verifica nulla — quindi verifica
        il verso opposto: un nome che non e' nell'insieme non e' ammesso.
        """
        self.assertNotIn("scripts/qualifica.py", gate.VALIDATORI)
        self.assertNotIn("scripts/fuzz_release.py", gate.VALIDATORI)


class TabelleProdotto(unittest.TestCase):
    def test_binario_esplicito_preserva_il_profilo_senza_ricompilare(self):
        from scripts import doc_runtime
        binary = gate.ROOT / 'target/gdb/debug/plenora-io.exe'
        tables = {'errors': []}
        with mock.patch.object(gate.subprocess, 'run') as build, \
                mock.patch.object(gate, 'product_docset', return_value=[]) as product, \
                mock.patch.object(gate, 'document_examples', return_value=[]), \
                mock.patch.object(gate, 'CONTROLLI', ()), \
                mock.patch.object(doc_runtime, 'run', return_value=(0, tables)), \
                mock.patch.object(doc_runtime, 'verify', return_value=[]) as verify:
            self.assertEqual(gate.main(['--binary', str(binary)]), 0)
        build.assert_not_called()
        product.assert_called_once_with(binary)
        verify.assert_called_once_with(binary, tables)

    def test_blocco_alterato_o_mancante_fallisce(self):
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            path = root / "README.md"
            start, end = gate.product_marker("versione"), gate.product_marker("versione", True)
            with mock.patch.object(gate, "ROOT", root), \
                    mock.patch.object(gate, "PRODUCT_DOCUMENTS", ("README.md",)), \
                    mock.patch.object(gate, "product_blocks", return_value={"versione": "versione corrente"}):
                path.write_text(start + "\n\nversione vecchia\n\n" + end, encoding="utf-8")
                self.assertTrue(gate.product_docset("unused"))
                self.assertFalse(gate.product_docset("unused", rewrite=True))
                self.assertFalse(gate.product_docset("unused"))
                path.write_text("", encoding="utf-8")
                self.assertTrue(gate.product_docset("unused"))

    def test_esempio_senza_attesa_o_con_esito_diverso_fallisce(self):
        import types
        with tempfile.TemporaryDirectory() as directory:
            root = pathlib.Path(directory)
            (root / "target").mkdir()
            path = root / "README.md"
            with mock.patch.object(gate, "ROOT", root), \
                    mock.patch.object(gate, "PRODUCT_DOCUMENTS", ("README.md",)), \
                    mock.patch.object(gate.subprocess, "run", return_value=types.SimpleNamespace(
                        returncode=0, stdout='{"status":"ok"}', stderr="")):
                path.write_text('```sh\nplenora-io catalog\n```', encoding="utf-8")
                self.assertTrue(gate.document_examples("unused"))
                path.write_text('```sh\n# esito: {"exit":3}\nplenora-io catalog\n```', encoding="utf-8")
                self.assertTrue(gate.document_examples("unused"))
                path.write_text('```sh\n# esito: {"exit":0,"status":"ok"}\nplenora-io catalog\n```', encoding="utf-8")
                self.assertFalse(gate.document_examples("unused"))


if __name__ == "__main__":
    unittest.main()
