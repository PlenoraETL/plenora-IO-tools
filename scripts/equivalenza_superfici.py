"""Sonda SDK e contenuto canonico per il test Rust delle tre superfici."""
import datetime
import hashlib
import json
from pathlib import Path
import subprocess
import sys

sys.path.insert(0, str(Path(__file__).resolve().parents[1] / 'sdk/python/src'))
from plenora_io import Client, Limits, PlenoraError, to_plain
import pyarrow as pa


def canonical(value):
    """JSON stabile anche per i valori Arrow non rappresentabili in JSON."""
    if isinstance(value, bytes):
        return {'hex': value.hex()}
    if isinstance(value, (datetime.date, datetime.time, datetime.datetime)):
        return value.isoformat()
    if isinstance(value, float):
        return {'float': value.hex()}
    if isinstance(value, dict):
        return {str(k): canonical(v) for k, v in sorted(value.items())}
    if isinstance(value, (list, tuple)):
        return [canonical(v) for v in value]
    return value


def content(path):
    with pa.memory_map(str(path), 'r') as source:
        table = pa.ipc.open_file(source).read_all()
    def metadata(value):
        return {k.decode(): v.decode() for k, v in sorted((value or {}).items())}
    schema = {'fields': [{'name': f.name, 'type': str(f.type), 'nullable': f.nullable,
                          'metadata': metadata(f.metadata)} for f in table.schema],
              'metadata': metadata(table.schema.metadata)}
    rows = canonical(table.to_pylist())
    digest = hashlib.sha256(json.dumps(rows, sort_keys=True, ensure_ascii=False).encode()).hexdigest()
    return {'schema': schema, 'rows': rows, 'data_sha256': digest, 'row_count': table.num_rows}


def outcome(document):
    if 'error' in document:
        return {'status': 'error', 'error': {k: document['error'].get(k)
                for k in ('code', 'category', 'phase', 'remote_effect', 'retry')}}
    # I byte fisici includono timestamp/header del contenitore; i dati si confrontano sotto.
    document = dict(document)
    document.pop('bytes_written', None)
    if document.get('delivered'):
        document['delivered'] = dict(document['delivered'])
        document['delivered'].pop('bytes_written', None)
    return {'status': 'ok', 'result': document}


def differences(left, right, path=''):
    if isinstance(left, dict) and isinstance(right, dict):
        return [d for key in sorted(left.keys() | right.keys())
                for d in differences(left.get(key), right.get(key), path + '/' + key)]
    if left != right:
        return [(path, left, right)]
    return []


def main():
    request = json.loads(Path(sys.argv[1]).read_text('utf-8'))
    client = Client(binary=request['binary'])
    options = {}
    if request.get('crs'):
        options['assume_crs'] = request['crs']
    if request.get('max_rows'):
        options['limits'] = Limits(max_rows=request['max_rows'])
    try:
        if request['operation'] == 'read':
            if request['format'] in ('gpkg', 'filegdb'):
                options['layer'] = 0
            if request['format'] in ('csv', 'xls') and not request['case'].endswith('geometry-false'):
                options['options'] = {'wkt_column': 'geometry'}
            result = client.read(request['source'], request['outputs'][2], **options)
        else:
            result = client.write(request['source'], request['outputs'][2],
                                  format=request['format'], **options)
        sdk = to_plain(result.raw)
    except PlenoraError as error:
        sdk = {'error': to_plain(error.to_dict())}
    outcomes = [outcome(d) for d in (*request['documents'], sdk)]
    assert outcomes[0] == outcomes[1] == outcomes[2], (request['case'], differences(outcomes[0], outcomes[1]), differences(outcomes[0], outcomes[2]))
    result = outcomes[0]
    if result['status'] == 'ok':
        data = []
        for index, path in enumerate(request['outputs']):
            if request['operation'] == 'write':
                arrow = str(Path(sys.argv[1]).with_name(f'reread-{index}.arrow'))
                command = [request['binary'], 'read', path, '--output', arrow]
                if not request['case'].endswith('geometry-false') and request['format'] in ('csv', 'xls'):
                    command += ['--assume-crs', request.get('crs') or 'OGC:CRS84']
                    if request['format'] in ('csv', 'xls'):
                        command += ['--in-opt', 'wkt_column=geometry']
                reread = subprocess.run(command, capture_output=True)
                assert reread.returncode == 0, reread.stdout.decode()
                assert json.loads(reread.stdout)['status'] == 'ok'
                path = arrow
            data.append(content(path))
        assert data[0] == data[1] == data[2], (request['case'], data)
        result['content'] = data[0]
    print(json.dumps({'case': request['case'], **result}, sort_keys=True, ensure_ascii=False))


if __name__ == '__main__':
    if sys.argv[1] == '--fixture-canonica':
        path = Path(sys.argv[2])
        with pa.OSFile(str(path), 'rb') as source:
            table = pa.ipc.open_file(source).read_all()
        fields = []
        columns = []
        for field, column in zip(table.schema, table.columns):
            if field.name == 'id':
                field = field.with_type(pa.int32())
                column = column.cast(pa.int32())
            metadata = dict(field.metadata or {})
            if metadata.get(b'ARROW:extension:name') == b'geoarrow.wkb':
                # La fixture fissa contiene esclusivamente due Point XY.
                metadata[b'plenora.geometry.dimensions'] = b'xy'
                metadata[b'plenora.geometry.types'] = b'point'
                metadata[b'plenora.geometry.types_declaration'] = b'exact'
            fields.append(field.with_metadata(metadata))
            columns.append(column)
        schema = pa.schema(fields, metadata=table.schema.metadata)
        table = pa.Table.from_arrays(columns, schema=schema)
        with pa.OSFile(str(path), 'wb') as output, pa.ipc.new_file(output, schema) as writer:
            writer.write_table(table)
    else:
        main()
