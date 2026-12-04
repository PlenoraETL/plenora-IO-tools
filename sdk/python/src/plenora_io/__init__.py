"""SDK Python per la CLI `plenora-io`.

Il protocollo v2, dal binario oppure dal modulo nativo della wheel abi3:
nessun download. Il confine pubblico di questo prodotto e' la busta JSON -- che
`release/cli-protocol-v2.json` ratifica campo per campo -- e l'API Rust e'
dichiarata `internal_unstable`. L'SDK si appoggia alla sola cosa che il
progetto promette.

# Che cosa c'e' oggi

La scoperta del binario, il manifesto dell'artefatto, il controllo del profilo,
`version()` del pacchetto, `Client.capabilities()` del binario, e i comandi:
`--version`, `catalog`, `inspect`, `layers`, `validate`, `read`, `write` e
`convert`. Con l'extra `plenora-io[pyarrow]`, `Client.read_table()` e
`Client.write()` da un oggetto Arrow (vedi `_arrow.py`).

# Il contratto Python

Il pacchetto e' scritto contro `plenora-python-sdk-v1` (PYTHON-SDK-1.0 di
plenora-contracts), requisito per requisito: la tabella di conformita' e le
deviazioni dichiarate stanno in `sdk/python/README.md`. `capabilities()`
dichiara la superficie `python_sdk` (PYTHON-SDK-1.0 §7). Il catalogo dei
contratti la dichiara per IO-tools dalla revisione `7f82263`; il manifesto di
adozione non la rivendica ancora (vedi `sdk/python/README.md`).

# Gli errori si distinguono per **categoria**, non per messaggio

`except NotFoundError` e non `if "non trovato" in str(errore)`. La categoria e'
un vocabolario chiuso del contratto; il messaggio e' curato per chi legge e ci
riserviamo di riscriverlo. Le diciotto sottoclassi di `CommandFailed`
corrispondono una a una alle categorie, e un gate lo verifica.
"""

from importlib import metadata as _metadata

from ._client import Client, TableRead
from ._discovery import PROFILI as _PROFILI
from ._discovery import Manifest
from ._errors import (
    AuthenticationError,
    AuthorizationError,
    BinaryNotFound,
    CancelledError,
    CommandFailed,
    ConflictError,
    CrsError,
    DataMappingError,
    ErrorEnvelope,
    ExecutionError,
    InternalError,
    InvalidArgumentError,
    InvalidConfigurationError,
    InvalidPlanError,
    IoError,
    ManifestError,
    NotFoundError,
    OptionalDependencyError,
    LocalIoError,
    CleanupError,
    PlenoraError,
    ProfileError,
    ProtocolError,
    ProtocolViolationError,
    ResourceLimitError,
    SchemaError,
    TimeoutError,
    TransientError,
    UnsupportedError,
    PackageMetadataError,
    ResultLookupError,
    UnexpectedError,
)
from ._errors import _dallo_sdk
from . import _confine as _confine
from ._contenitori import FrozenDict, FrozenList, json_default, to_plain
from ._limits import Limits
from ._models import (
    Capabilities,
    CapabilityInterface,
    CapabilityOperation,
    Catalog,
    ConvertResult,
    ConvertedLayer,
    CrsProposal,
    CrsResolution,
    DbfEncodingProposal,
    Delivered,
    Driver,
    Fidelity,
    FidelityReason,
    Field,
    FormatDescriptor,
    Geometry,
    GeometryProposal,
    Inspect,
    Layer,
    LayerSummary,
    Layers,
    LossCount,
    LossExample,
    LossReport,
    PropertyChange,
    PropertyEffect,
    Proposals,
    RowEstimate,
    Omissions,
    OperationContent,
    OperationControls,
    Validation,
    Version,
    WriteInput,
    WriteResult,
)
from ._process import NativeRunner, Runner
from ._async_client import AsyncClient

#: I profili della distribuzione, come contenitore dell'SDK: un attributo
#: pubblico non e' mai una `tuple` o una `list` di Python (README, «Il confine
#: delle garanzie»).
PROFILES = FrozenList(list(_PROFILI))

#: La versione dell'SDK, e la **sola** sorgente autorevole.
#:
#: `pyproject.toml` la legge da qui con `dynamic`, invece di ripeterla:
#: scritta in due posti sarebbe divergita alla prima release fatta di fretta, e
#: il pacchetto avrebbe dichiarato una versione e importato un'altra.
#:
#: E' la versione del workspace e della wheel nativa; il gate SDK verifica
#: l'allineamento. Client.version() interroga invece il backend in uso.
__version__ = "12.1.0"

#: Il protocollo verificato su ogni busta, inclusa quella di versione.
#: l'SDK non pretende di capire una busta che ne dichiari un altro.
PROTOCOL_VERSION = 2

#: Il nome della distribuzione, come pip la registra.
DISTRIBUTION = "plenora-io"


def version() -> str:
    """La versione del pacchetto **installato**, dai suoi metadati.

    PYTHON-SDK-1.0 §2: `version()` rende cio' che
    `importlib.metadata.version("plenora-io")` rende. Non e' la versione del
    binario -- quella la dice `Client.version()` -- ne' una copia di
    `__version__`: e' la lettura dei metadati, e lo smoke del pacchetto
    installato verifica che coincidano con `__version__` e con il nome della
    wheel.

    Da un checkout non installato i metadati non ci sono, e la funzione lo
    dice con `PackageMetadataError` invece di ripiegare su `__version__`: un
    ripiego risponderebbe anche quando la domanda -- che cosa e' installato --
    non ha risposta. Era `PackageNotFoundError`, fuori dalla gerarchia.
    """
    try:
        letta = _metadata.version(DISTRIBUTION)
    except Exception:  # noqa: BLE001 - il confine traduce tutto, apposta
        raise _dallo_sdk(PackageMetadataError, "pacchetto.non_installato") from None
    if type(letta) is not str:
        raise _dallo_sdk(PackageMetadataError, "pacchetto.senza_versione")
    return letta

from ._sources import Archivio, Bytes, LimitiArchivio
from ._models import Riconoscimento, ElencoArchivio, LimiteArchivio, VoceArchivio

__all__ = [
    "Archivio",
    "Bytes",
    "ElencoArchivio",
    "Riconoscimento",
    "LimiteArchivio",
    "LimitiArchivio",
    "VoceArchivio",
    "DISTRIBUTION",
    "AuthenticationError",
    "AuthorizationError",
    "BinaryNotFound",
    "CancelledError",
    "Capabilities",
    "CapabilityInterface",
    "CapabilityOperation",
    "Catalog",
    "Client",
    "AsyncClient",
    "CommandFailed",
    "ConflictError",
    "ConvertResult",
    "ConvertedLayer",
    "CrsError",
    "CrsProposal",
    "CrsResolution",
    "DataMappingError",
    "DbfEncodingProposal",
    "Delivered",
    "Driver",
    "ErrorEnvelope",
    "ExecutionError",
    "Fidelity",
    "FidelityReason",
    "Field",
    "FormatDescriptor",
    "FrozenDict",
    "FrozenList",
    "Geometry",
    "GeometryProposal",
    "Inspect",
    "InternalError",
    "InvalidArgumentError",
    "InvalidConfigurationError",
    "InvalidPlanError",
    "IoError",
    "Layer",
    "LayerSummary",
    "Layers",
    "Limits",
    "LossCount",
    "LossExample",
    "LossReport",
    "PropertyChange",
    "PropertyEffect",
    "Proposals",
    "RowEstimate",
    "Manifest",
    "ManifestError",
    "NativeRunner",
    "NotFoundError",
    "Omissions",
    "OperationContent",
    "OperationControls",
    "OptionalDependencyError",
    "LocalIoError",
    "CleanupError",
    "PROFILES",
    "PROTOCOL_VERSION",
    "PackageMetadataError",
    "ResultLookupError",
    "UnexpectedError",
    "PlenoraError",
    "ProfileError",
    "ProtocolError",
    "ProtocolViolationError",
    "ResourceLimitError",
    "Runner",
    "SchemaError",
    "TableRead",
    "TimeoutError",
    "TransientError",
    "UnsupportedError",
    "Validation",
    "Version",
    "WriteInput",
    "WriteResult",
    "__version__",
    "json_default",
    "to_plain",
    "version",
]

# La rete (vedi `confine.py`): ogni classe e ogni funzione esportata, salvo le
# eccezioni, passa da `_confinato`. Qui e non classe per classe, perche' l'elenco
# delle cose pubbliche e' `__all__`, e una prova lo confronta con cio' che e'
# avvolto: un nome nuovo esportato senza rete non puo' sfuggire.
_confine._registra_modelli(globals())
_confine._confina_esportati(globals(), __all__)
