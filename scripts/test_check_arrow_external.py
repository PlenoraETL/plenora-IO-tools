"""La guardia di routing deve rilevare bypass e nuovi chiamanti."""
import contextlib
import io
from pathlib import Path
import shutil
import tempfile
import unittest
from unittest.mock import patch

from scripts import check_arrow_external as guard

NATIVE_PROOF = True  # Il censimento syn compila l'estrattore Rust.


class RoutingArrow(unittest.TestCase):
    def setUp(self):
        (guard.ROOT / "target").mkdir(exist_ok=True)
        self.directory = tempfile.TemporaryDirectory(dir=guard.ROOT / "target")
        self.addCleanup(self.directory.cleanup)
        self.root = Path(self.directory.name)
        paths = list((guard.ROOT / "crates").rglob("*.rs"))
        paths += list((guard.ROOT / "sdk/python/src/plenora_io").rglob("*.py"))
        paths += [guard.ROOT / name for name in (
            "sdk/python/src/plenora_io/_client.py",
            "sdk/python/src/plenora_io/_arrow.py",
            "assurance/registries/limiti-arrow-c.json",
        )]
        for source in paths:
            target = self.root / source.relative_to(guard.ROOT)
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(source, target)

    def run_guard(self):
        with patch.object(guard, "ROOT", self.root), contextlib.redirect_stdout(io.StringIO()):
            guard.main(runtime=False)

    def change(self, name, old, new):
        path = self.root / name
        source = path.read_text(encoding="utf-8")
        self.assertIn(old, source)
        path.write_text(source.replace(old, new), encoding="utf-8")

    def test_current_routes(self):
        self.run_guard()

    def test_missing_sizer_guard(self):
        self.change("crates/driver-csv/src/lib.rs", "validate_external_batch(", "bypass(")
        with self.assertRaises(AssertionError):
            self.run_guard()

    def test_new_memory_caller(self):
        path = self.root / "crates/driver-csv/src/new.rs"
        path.write_text("fn bypass(batch: &RecordBatch) { incremental_batch_memory_size(batch); }")
        with self.assertRaises(AssertionError):
            self.run_guard()

    def test_missing_writer_guard(self):
        self.change("crates/driver-csv/src/lib.rs", "with_write_validation(", "bypass(")
        with self.assertRaises(AssertionError):
            self.run_guard()

    def test_reader_bypass(self):
        self.change("crates/plenora-io-core/src/driver/reader_adapters.rs",
                    "super::next_external_batch(self.inner.as_mut())", "self.inner.next_batch()")
        with self.assertRaises(AssertionError):
            self.run_guard()

    def test_python_missing_validation(self):
        self.change("sdk/python/src/plenora_io/_arrow.py", "batch.validate(full=True)", "pass")
        with self.assertRaises(AssertionError):
            self.run_guard()

    def test_python_shallow_validation(self):
        self.change("sdk/python/src/plenora_io/_arrow.py", "full=True", "full=False")
        with self.assertRaises(AssertionError):
            self.run_guard()





    def assert_forbidden_api(self, source):
        from scripts.arrow_public_api import check
        path = self.root / 'crates/plenora-io-core/src/new.rs'
        path.write_text(source, encoding='utf-8')
        with self.assertRaisesRegex(AssertionError, 'alias o bound Arrow vietati'):
            check(self.root)

    def test_impl_associated_arrow_type_exact_scenario(self):
        self.assert_forbidden_api('impl Sink for Thing { type Payload = arrow_array::ArrayRef; fn ingest(&self, x: Self::Payload) {} }')

    def test_trait_associated_arrow_default(self):
        self.assert_forbidden_api('pub trait Sink { type Payload = arrow_array::ArrayRef; fn ingest(&self, x: Self::Payload); }')

    def test_trait_associated_arrow_bound(self):
        self.assert_forbidden_api('pub trait Sink { type Payload: Send + arrow_array::Array; fn ingest(&self, x: Self::Payload); }')



    def test_arrow_alias_forms_are_forbidden(self):
        for source in (
            'use arrow_array::ArrayRef as Payload; pub fn ingest(x: Payload) {}',
            'pub use arrow_array::ArrayRef as Payload;',
            'pub type Payload = arrow_array::ArrayRef;',
            'type Payload = arrow_array::ArrayRef; pub fn ingest(x: Payload) {}',
            'mod nested { pub type Payload = arrow_array::ArrayRef; } pub fn ingest(x: nested::Payload) {}',
            'type Payload = arrow_array::ArrayRef; impl Sink for Thing { type Input = Payload; fn ingest(x: Self::Input) {} }',
        ):
            with self.subTest(source=source):
                self.assert_forbidden_api(source)

    def test_arrow_bounds_in_every_position_are_forbidden(self):
        for source in (
            'pub fn ingest<T: arrow_array::Array + Send>(x: T) {}',
            'pub fn ingest<T: Send + arrow_array::Array>(x: T) {}',
            'pub fn ingest<T>(x: T) where T: Send + arrow_array::Array {}',
            'pub fn ingest(x: impl Send + arrow_array::Array) {}',
            'impl<T: Send + arrow_array::Array> Thing<T> { pub fn ingest(x: T) {} }',
            'impl<T> Thing<T> where T: Send + arrow_array::Array { pub fn ingest(x: T) {} }',
            'pub trait Sink<T: Send + arrow_array::Array> { fn ingest(x: T); }',
            'pub fn ingest<T: Into<arrow_array::ArrayRef>>(x: T) {}',
            'pub struct Thing<T: Send + arrow_array::Array>(T);',
            'pub trait Sink: Send + arrow_array::Array {}',
            'pub trait Sink { fn ingest<T: Send + arrow_array::Array>(x: T); }',
            'impl Sink for Thing { fn ingest(x: impl Send + arrow_array::Array) {} }',
        ):
            with self.subTest(source=source):
                self.assert_forbidden_api(source)

    def test_catalog_comes_from_locked_dependencies(self):
        from scripts.arrow_public_api import extract
        catalog = next(r['items'] for r in extract(self.root) if r['kind'] == 'catalog')
        self.assertIn('ArrayRef', catalog['arrow_array'])
        self.assertIn('DataType', catalog['arrow_schema'])
        self.assertIn('ParquetMetaData', catalog['parquet'])
        self.assertGreater(sum(map(len, catalog.values())), 500)


    def test_renderer_validation_cannot_move_into_row_loop(self):
        self.change('crates/driver-csv/src/lib.rs',
                    'let cells = ValidatedArray::columns(batch.columns())?;',
                    'for row in 0..batch.num_rows() { let cells = ValidatedArray::columns(batch.columns())?; }')
        with self.assertRaises(AssertionError):
            self.run_guard()

    def test_raw_renderer_cannot_return_to_row_loop(self):
        self.change('crates/driver-csv/src/lib.rs', 'col.json(row)?',
                    'driver_common::json_from_array(col, row)?')
        with self.assertRaises(AssertionError):
            self.run_guard()




    def test_missing_renderer_full_validation(self):
        self.change('crates/driver-common/src/lib.rs',
                    'data.validate_full().map_err(', 'data.validate().map_err(')
        with self.assertRaises((AssertionError, ValueError)):
            self.run_guard()






class IpcPrefixRouting(unittest.TestCase):
    def test_current_decoders_limit_before_validation(self):
        guard.check_ipc_prefix((guard.ROOT / "crates/driver-ipc/src/lib.rs").read_text(encoding="utf-8"))

    def test_a_full_batch_validation_is_rejected(self):
        source = (guard.ROOT / "crates/driver-ipc/src/lib.rs").read_text(encoding="utf-8")
        source = source.replace("b.slice(0, b.num_rows().min(remaining))", "b", 1)
        with self.assertRaisesRegex(AssertionError, "before value validation"):
            guard.check_ipc_prefix(source)
