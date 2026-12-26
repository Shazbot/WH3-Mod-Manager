#!/usr/bin/env python3
"""Execute the logger of the generated manifest at a relocated base with Win64 fixtures (Linux).

Lua behavior uses a separate Lua 5.3 fixture, not the game's live Lua VM. Needs liblua5.3, gcc, keystone and the
extracted vanilla scripts (wh3dump).

    python3 -B tools/nativePatchPackages/test_logging.py
"""
import base64
import ctypes as C
import hashlib
import json
import mmap
import os
from pathlib import Path
import re
import struct
import tempfile
import threading
import time
import unittest

from keystone import Ks, KS_ARCH_X86, KS_MODE_64

import export_load_patches as load
import export_logging as exporter

SOURCES = Path(__file__).resolve().parent / 'native_logging'
MANIFEST = load.OUTPUT / 'native_logging.wh3patch.json'
DUMP = Path('/mnt/k/projects/wh3dump/script')


def asm(text, at):
    return bytes(Ks(KS_ARCH_X86, KS_MODE_64).asm(text, at)[0])


class Image:
    """The manifest's blocks in one mapping; game addresses become trampolines into the fixtures."""

    def __init__(self, manifest, functions, fixture):
        self.manifest, self.fixture = manifest, fixture
        self.mem = mmap.mmap(-1, 0x200000, prot=7)
        self.address = C.addressof(C.c_char.from_buffer(self.mem))
        fixture.fixture_api.argtypes = [C.c_uint]
        fixture.fixture_api.restype = C.c_void_p
        cursor = 0
        self.blocks = {}
        for block in manifest['blocks']:
            cursor = (cursor + 0xfff) & ~0xfff
            self.blocks[block['id']] = cursor
            data = base64.b64decode(block['source']['base64']) if 'base64' in block['source'] else bytes(block['size'])
            self.mem[cursor:cursor + len(data)] = data
            cursor += len(data)
        # Fake game: one 4 KiB page per signature, one trampoline or pointer slot per external symbol.
        self.signatures = {item['id']: 0x100000 + 0x1000 * i for i, item in enumerate(manifest['signatures'])}
        self.externals = {}
        imports = list(exporter.IMPORTS)
        lua = list(exporter.LUA)
        for index, name in enumerate(n for n in manifest['symbols'] if n.startswith(('lua_', 'win_')) and not n.endswith('_call')):
            at = 0x1c0000 + 32 * index
            self.externals[name] = at
            if name.startswith('win_'):
                struct.pack_into('<Q', self.mem, at, fixture.fixture_api(imports.index(name[4:])))
            else:
                self.jump_at(at, fixture.fixture_api(10 + lua.index(name)))
        # original_io/original_close continue at the hooked entry + 5.
        for name, api in (('original_io', 17), ('original_close', 18)):
            self.jump_at(self.signatures[name] + manifest['symbols'][name]['offset'] + 5, fixture.fixture_api(api))
        for item in manifest['fixups']:
            if 'block' in item['at']:
                at = self.blocks[item['at']['block']] + item['at']['offset']
                target = self.resolve(item['target']) + item['addend']
                struct.pack_into('<i', self.mem, at, target - self.resolve(item['relative_to']))
        self.writes = {}
        self.functions = {}
        self.cursor = 0x180000
        for name, (start, length) in functions.items():
            # SysV four-argument -> Win64 including shadow space/alignment.
            code = self.cursor
            self.place_at(code, 'sub rsp, 0x28; mov r9, rcx; mov r8, rdx; mov rdx, rsi; mov rcx, rdi; '
                          f'call {self.blocks["logging_code"] + start:#x}; add rsp, 0x28; ret')
            self.functions[name] = C.CFUNCTYPE(C.c_uint64, C.c_uint64, C.c_uint64, C.c_uint64, C.c_uint64)(self.address + code)
            self.cursor += 64
        fixture.fixture_bindings.argtypes = [C.c_void_p] * 3
        fixture.fixture_bindings(*[self.address + self.blocks['logging_code'] + functions[x][0]
                                   for x in ('binding_open', 'binding_write', 'binding_flush')])

    def resolve(self, reference):
        if 'block' in reference:
            return self.blocks[reference['block']] + reference['offset']
        if 'signature' in reference:
            return self.signatures[reference['signature']] + reference.get('offset', 0)
        name = reference['symbol']
        if name in self.externals:
            return self.externals[name]
        return self.resolve(self.manifest['symbols'][name])

    def place_at(self, at, text):
        code = asm(text, at)
        self.mem[at:at + len(code)] = code

    def place(self, signature, offset, text):
        self.place_at(self.signatures[signature] + self.manifest['symbols'][signature]['offset'] + offset, text)

    def jump_at(self, rva, target):
        self.mem[rva:rva + 12] = b'\x48\xb8' + struct.pack('<Q', target) + b'\xff\xe0'

    def write_at(self, write_id):
        item = next(w for w in self.manifest['writes'] if w['id'] == write_id)
        return self.resolve(item['at'])

    def stub(self, write_id):
        """The stub a write jumps to."""
        item = next(f for f in self.manifest['fixups'] if f['at'].get('write') == write_id)
        return self.address + self.blocks[item['target']['block']] + item['target']['offset']

    def thunk(self, setup, target, call=True):
        """SysV entry: run `setup`, then call (or jump to) the Win64 code at `target`."""
        at = self.cursor
        self.cursor += 64
        if call:
            text = f'push rbx; push rdi; sub rsp, 0x28; {setup}; mov rax, {target:#x}; call rax; add rsp, 0x28; pop rdi; pop rbx; ret'
        else:
            text = f'{setup}; mov r11, {target:#x}; jmp r11'
        self.place_at(at, text)
        return self.address + at

    def call(self, name, *args):
        return self.functions[name](*(list(args) + [0] * (4 - len(args))))

    def open(self, slot, path=None):
        if path is None:
            path = b'lua_mod_log.txt' if slot == 3 else f'script_log_181026_{1800 + slot}.txt'.encode()
        p = C.create_string_buffer(192)
        s = C.create_string_buffer(path)
        result = self.call('open_stream', slot, C.addressof(s), len(path), C.addressof(p))
        return p.value if result else None

    def write(self, path, payload):
        p, s = C.create_string_buffer(path), C.create_string_buffer(payload)
        return self.call('write_stream', C.addressof(p), len(path), C.addressof(s), len(payload))

    def attach(self, slot, path):
        p, s = C.create_string_buffer(192), C.create_string_buffer(path)
        result = self.call('attach_stream', slot, C.addressof(s), len(path), C.addressof(p))
        return p.value if result else None

    def close(self):
        self.call('logging_exit', 0)
        self.fixture.fixture_join()
        self.mem = None


class Lua:
    def __init__(self, image):
        self.image = image
        self.lib = C.CDLL('/lib/x86_64-linux-gnu/liblua5.3.so.0')
        lib = self.lib
        lib.luaL_newstate.restype = C.c_void_p
        lib.luaL_openlibs.argtypes = [C.c_void_p]
        lib.luaL_loadbufferx.argtypes = [C.c_void_p, C.c_char_p, C.c_size_t, C.c_char_p, C.c_char_p]
        lib.lua_pcallk.argtypes = [C.c_void_p, C.c_int, C.c_int, C.c_int, C.c_ssize_t, C.c_void_p]
        lib.lua_tolstring.argtypes = [C.c_void_p, C.c_int, C.POINTER(C.c_size_t)]
        lib.lua_tolstring.restype = C.c_char_p
        lib.lua_setglobal.argtypes = [C.c_void_p, C.c_char_p]
        lib.lua_settop.argtypes = [C.c_void_p, C.c_int]
        self.state = lib.luaL_newstate()
        lib.luaL_openlibs(self.state)
        self.image.call('logging_io', self.state)
        lib.lua_setglobal(self.state, b'io')

    def eval(self, text, execute=True):
        text = text.encode() if isinstance(text, str) else text
        status = self.lib.luaL_loadbufferx(self.state, text, len(text), b'@fixture', None)
        if not status and execute:
            status = self.lib.lua_pcallk(self.state, 0, 0, 0, 0, None)
        if status:
            message = self.lib.lua_tolstring(self.state, -1, None)
            raise AssertionError(message.decode() if message else str(status))
        self.lib.lua_settop(self.state, 0)

    def close(self):
        if self.state:
            self.image.call('logging_close', self.state)
            self.state = None


class LoggingTests(unittest.TestCase):
    @classmethod
    def setUpClass(cls):
        cls.temp = tempfile.TemporaryDirectory(prefix='wh3-logging-tests-')
        cls.root = Path(cls.temp.name)
        exporter.run('gcc', '-shared', '-fPIC', '-O2', '-Wall', '-Wextra', '-Werror',
                     SOURCES / 'fixture.c', '/lib/x86_64-linux-gnu/liblua5.3.so.0',
                     '-Wl,-rpath,/lib/x86_64-linux-gnu', '-pthread', '-o', cls.root / 'fixture.so')
        cls.fixture = C.CDLL(str(cls.root / 'fixture.so'))
        cls.manifest = json.loads(MANIFEST.read_text(encoding='utf8'))
        externals = {name: 0x20000000 + 8 * i for i, name in enumerate(cls.externals(cls.manifest))}
        externals.update(original_io=exporter.CODE_BASE, original_close=exporter.CODE_BASE + 16)
        for name in exporter.IMPORTS:
            externals.setdefault('win_' + name, 0x20100000)
        blob, values, _, elf = exporter.compile_backend(externals, cls.root)
        cls.functions = {name: (start - exporter.CODE_BASE, size) for name, (start, size, kind) in values.items()
                         if kind.lower() == 't' and size}
        code = next(block for block in cls.manifest['blocks'] if block['id'] == 'logging_code')
        assert code['size'] == 32 + len(blob), 'the manifest was not built from this logger.c'
        cls.cfi = exporter.run('readelf', '--debug-dump=frames', elf)
        cls.vanilla = {'script/' + name: (DUMP / name).read_bytes() for name in
            ('all_scripted.lua', '_lib/lib_campaign_manager.lua', '_lib/lib_battle_manager.lua', '_lib/lib_mod_loader.lua')}

    @staticmethod
    def externals(manifest):
        return sorted(name for name in manifest['symbols']
                      if name.startswith(('lua_', 'win_')) and not name.endswith('_call'))

    @classmethod
    def tearDownClass(cls):
        cls.temp.cleanup()

    def setUp(self):
        self.testdir = tempfile.TemporaryDirectory(dir=self.root)
        self.oldcwd = Path.cwd()
        os.chdir(self.testdir.name)
        self.fixture.fixture_fault(0, 0)
        self.image = Image(self.manifest, self.functions, self.fixture)
        self.vms = []

    def tearDown(self):
        for vm in self.vms:
            vm.close()
        self.image.close()
        os.chdir(self.oldcwd)
        self.testdir.cleanup()

    def vm(self):
        vm = Lua(self.image); self.vms.append(vm)
        return vm

    def logpath(self, mode):
        return Path('script_log_181026_' + {'frontend':'1800', 'campaign':'1801', 'battle':'1802'}[mode] + '.txt')

    def setup_logging(self, mode='campaign', stamp=None, patch=True):
        vm = self.vm()
        vm.eval('''
            local native_print = print;
            console = {};
            print = function(s) console[#console + 1] = s end;
            common = {tweaker_value = function() return "1" end,
                show_error = function() end, show_error_with_callstack = function() end};
            registry_writes = {};
            ScriptedValueRegistry = {new = function() return {
                SavePersistentBool = function(self, key, value)
                    registry_writes[key] = (registry_writes[key] or 0) + 1 end,
                LoadPersistentBool = function() return false end} end};
            get_timestamp = function() return "<0.0s>" end;
        ''')
        vm.eval('core = {is_campaign = function() return ' + str(mode == 'campaign').lower() +
                ' end, is_battle = function() return ' + str(mode == 'battle').lower() + ' end};')
        stamp = stamp or self.logpath(mode).stem[len('script_log_'):]
        vm.eval('''
            date_calls = 0;
            os.date = function(format)
                assert(format == "%d%m%y_%H%M");
                date_calls = date_calls + 1;
                return "''' + stamp + '''";
            end;
        ''')
        source = self.vanilla['script/all_scripted.lua'].decode().replace('\r\n', '\n')
        vm.eval(source[source.index('function script_error('):source.index('-- script logging')])
        vm.eval(source[source.index('-- script logging'):source.index('--- @section Output')])
        vm.eval('assert(date_calls == 1); assert(__logfile_path == "script_log_' + stamp + '.txt"); assert(logfile_path == __logfile_path);')
        vm.eval(source[source.index('function remap_outputs('):source.index('-- call the remap function')])
        vm.eval('out = remap_outputs({ui = function(s) console[#console + 1] = s end}, true);')
        if patch: self.patch(vm)
        return vm

    def patch(self, vm):
        vm.eval(exporter.BOOTSTRAP.read_bytes())

    def test_small_writes_are_batched_and_worker_flushes(self):
        path = self.image.open(1)
        writes = self.fixture.fixture_counter(0)
        opens = self.fixture.fixture_counter(1)
        for i in range(500):
            self.assertEqual(self.image.write(path, b'hello\n'), 1)
        deadline = time.monotonic() + 2
        while Path(path.decode()).stat().st_size != 3000 and time.monotonic() < deadline:
            time.sleep(0.02)
        self.assertEqual(Path(path.decode()).read_bytes(), b'hello\n' * 500)
        self.assertLess(self.fixture.fixture_counter(0) - writes, 20)
        self.assertEqual(self.fixture.fixture_counter(1), opens)

    def test_native_attach_preserves_startup_and_appends_at_end(self):
        path = b'script_log_181026_1840.txt'
        Path(path.decode()).write_bytes(b'vanilla startup\n')
        self.assertEqual(self.image.attach(1, path), path)
        self.image.write(path, b'native output\n')
        self.image.call('flush_all')
        self.assertEqual(Path(path.decode()).read_bytes(), b'vanilla startup\nnative output\n')
        # An independent vanilla writer can append between native batches.
        with Path(path.decode()).open('ab') as f: f.write(b'other writer\n')
        self.image.write(path, b'last\n'); self.image.call('flush_all')
        self.assertEqual(Path(path.decode()).read_bytes(), b'vanilla startup\nnative output\nother writer\nlast\n')

    def test_bootstrap_preserves_early_script_and_modlog_output(self):
        vm = self.setup_logging(patch=False)
        source = self.vanilla['script/_lib/lib_mod_loader.lua'].decode().replace('\r\n', '\n')
        vm.eval(source[:source.index('-- load mods here')])
        vm.eval('out("early out"); ModLog("early mod"); old_out=out; old_error=script_error; old_modlog=ModLog; old_call=getmetatable(out).__call;')
        header = self.logpath('campaign').read_bytes()
        self.patch(vm)
        vm.eval('out("native out"); ModLog("native mod"); assert(io.wh3_log_flush());')
        self.assertTrue(self.logpath('campaign').read_bytes().startswith(header))
        self.assertEqual(Path('lua_mod_log.txt').read_text(), 'early mod\nnative mod\n')
        vm.eval('assert(out==old_out and script_error==old_error and ModLog==old_modlog and getmetatable(out).__call==old_call); saved_open=io.open;')
        self.patch(vm)
        vm.eval('assert(io.open==saved_open);')

    def test_bootstrap_routes_only_known_write_paths_and_reuses_native_handle(self):
        vm = self.setup_logging(patch=False)
        vm.eval('''
            old_open=io.open; delegated={};
            io.open=function(path, access, ...)
                delegated[#delegated+1]={path,access};
                return old_open(path, access, ...);
            end;
        ''')
        self.patch(vm)
        opens = self.fixture.fixture_counter(1)
        vm.eval('''
            for i=1,500 do out("message " .. i) end;
            assert(#delegated==0);
            local f=assert(io.open("script_log_181026_1999.txt", "a")); f:write("other"); f:close();
            assert(#delegated==1);
            f=assert(io.open(__logfile_path, "r")); assert(io.type(f)=="file"); f:close();
            assert(#delegated==2);
            assert(io.wh3_log_flush());
        ''')
        self.assertEqual(self.fixture.fixture_counter(1) - opens, 1)
        self.assertIn('message 500', self.logpath('campaign').read_text())

    def test_bootstrap_respects_logging_disabled_and_explicit_truncate(self):
        vm = self.setup_logging()
        vm.eval('''
            out("before truncate");
            local f=assert(io.open(__logfile_path,"w")); f:write("replacement"); f:close();
            assert(io.wh3_log_flush());
        ''')
        self.assertEqual(self.logpath('campaign').read_text(), 'replacement')
        opens = self.fixture.fixture_counter(1)
        vm.eval('''
            __write_output_to_logfile=false;
            out("disabled");
            local f=assert(io.open(__logfile_path,"a")); assert(io.type(f)=="file");
            f:write(" vanilla"); f:close();
        ''')
        self.assertEqual(self.fixture.fixture_counter(1), opens)
        self.assertEqual(self.logpath('campaign').read_text(), 'replacement vanilla')

    def test_large_message_short_writes_and_embedded_nul(self):
        path = self.image.open(2)
        payload = (bytes(range(256)) * 800) + b'final\0bytes'
        self.fixture.fixture_fault(137, 0)
        self.assertEqual(self.image.write(path, payload), 1)
        self.assertEqual(self.image.call('flush_all'), 1)
        self.assertEqual(Path(path.decode()).read_bytes(), payload)

    def test_failure_preserves_pending_bytes_without_duplicate_replay(self):
        path = self.image.open(1)
        self.fixture.fixture_fault(0, 1)
        self.assertEqual(self.image.write(path, b'pending'), 1)
        self.assertEqual(self.image.call('flush_all'), 0)
        self.assertEqual(Path(path.decode()).read_bytes(), b'')
        self.fixture.fixture_fault(0, 0)
        self.assertEqual(self.image.call('flush_all'), 1)
        self.assertEqual(Path(path.decode()).read_bytes(), b'pending')
        self.assertEqual(self.image.call('flush_all'), 1)
        self.assertEqual(Path(path.decode()).read_bytes(), b'pending')

    def test_backpressure_is_bounded_and_failure_is_reported(self):
        path = self.image.open(1)
        self.fixture.fixture_fault(0, 1)
        self.assertEqual(self.image.write(path, b'x' * 70000), 0)
        self.fixture.fixture_fault(0, 0)
        self.image.call('flush_all')
        self.assertEqual(Path(path.decode()).read_bytes(), b'x' * 65536)

    def test_partial_then_failed_write_retries_only_unwritten_suffix(self):
        path = self.image.open(1)
        self.image.write(path, b'0123456789')
        self.fixture.fixture_fault(3, 2)
        self.assertEqual(self.image.call('flush_all'), 0)
        self.assertEqual(Path(path.decode()).read_bytes(), b'012')
        self.fixture.fixture_fault(0, 0)
        self.assertEqual(self.image.call('flush_all'), 1)
        self.assertEqual(Path(path.decode()).read_bytes(), b'0123456789')

    def test_sessions_are_distinct_and_old_paths_cannot_misroute(self):
        paths = [self.image.open(slot) for slot in range(3)]
        for slot, path in enumerate(paths):
            self.image.write(path, str(slot).encode())
        old = paths[1]
        replacement = self.image.open(1, b'script_log_181026_1810.txt')
        self.assertNotEqual(old, replacement)
        self.assertEqual(Path(old.decode()).read_bytes(), b'1')
        self.assertEqual(self.image.write(old, b'wrong'), 0)
        self.image.write(replacement, b'new')
        self.image.call('flush_all')
        self.assertEqual(Path(replacement.decode()).read_bytes(), b'new')
        for slot in (0, 2):
            self.assertEqual(Path(paths[slot].decode()).read_bytes(), str(slot).encode())

    def test_collision_matches_vanilla_truncate_behavior(self):
        expected = 'script_log_181026_1801.txt'
        Path(expected).write_bytes(b'keep')
        path = self.image.open(1)
        self.assertEqual(path.decode(), expected)
        self.assertEqual(Path(expected).read_bytes(), b'')

    def test_cross_mode_same_minute_retires_old_buffer_before_truncation(self):
        path = self.image.open(0)
        self.image.write(path, b'old pending output')
        self.assertEqual(self.image.open(1, path), path)
        self.image.write(path, b'new environment')
        self.image.call('flush_all')
        self.assertEqual(Path(path.decode()).read_bytes(), b'new environment')

    def test_rejects_invalid_native_open_and_unknown_destinations(self):
        self.assertIsNone(self.image.open(99))
        self.assertIsNone(self.image.open(1, b'../../escape'))
        self.assertIsNone(self.image.open(1, b'script_log_' + b'1' * 192 + b'.txt'))
        self.assertIsNone(self.image.open(1, b''))
        self.assertEqual(self.image.write(b'unknown', b'data'), 0)

    def test_concurrent_producers_keep_records_intact(self):
        path = self.image.open(2)
        def produce(number):
            for i in range(300):
                self.assertEqual(self.image.write(path, f'{number}:{i}\n'.encode()), 1)
        threads = [threading.Thread(target=produce, args=(i,)) for i in range(4)]
        for t in threads: t.start()
        for t in threads: t.join()
        self.image.call('flush_all')
        lines = Path(path.decode()).read_text().splitlines()
        self.assertEqual(len(lines), 1200)
        self.assertEqual(set(lines), {f'{n}:{i}' for n in range(4) for i in range(300)})

    def test_lua_default_channels_tabs_and_registry(self):
        vm = self.setup_logging()
        vm.eval('''
            out("first"); out("second"); out.inc_tab(); out("tabbed"); out.dec_tab();
            out.ui("ui first"); out.ui("ui second");
            assert(registry_writes.out_touched == 3);
            assert(registry_writes["out.ui_touched"] == 2);
            assert(io.wh3_log_flush());
        ''')
        contents = self.logpath('campaign').read_text()
        self.assertIn('[out] <0.0s>     first\n', contents)
        self.assertIn('[out] <0.0s>     \ttabbed\n', contents)
        self.assertIn('[ui] <0.0s>     ui first\n', contents)

    def test_actual_campaign_and_battle_overrides_use_native_sink(self):
        for mode, source_name in [('campaign', '_lib/lib_campaign_manager.lua'), ('battle', '_lib/lib_battle_manager.lua')]:
            vm = self.setup_logging(mode)
            source = self.vanilla['script/' + source_name].decode().replace('\r\n', '\n')
            start = source.index('getmetatable(out).__call = function')
            end_marker = '\n\t-- output' if mode == 'campaign' else '\n\t-- set up script failure'
            code = source[start:source.index(end_marker, start)]
            vm.eval('''
                is_string = function(x) return type(x) == "string" end;
                is_number = function(x) return type(x) == "number" end;
                is_boolean = function(x) return type(x) == "boolean" end;
                is_nil = function(x) return x == nil end;
                b = {time_elapsed_ms = function() return 123 end};
            ''' + code + '\nout("' + mode + ' message");')
            vm.close()  # Exact native lua_close wrapper flushes after finalizers.
            log = self.logpath(mode).read_text()
            self.assertIn(mode + ' message\n', log)
            self.assertIn('[out] <0.0s>', log) if mode == 'campaign' else self.assertIn('<123ms>', log)

    def test_vm_destruction_finalizers_and_next_environment(self):
        vm = self.setup_logging('frontend')
        vm.eval('''
            out("frontend pending");
            finalizer = setmetatable({}, {__gc = function() out("frontend finalizer") end});
        ''')
        vm.close()
        front = self.logpath('frontend').read_text()
        self.assertIn('frontend pending\n', front)
        self.assertIn('frontend finalizer\n', front)
        vm = self.setup_logging('campaign')
        vm.eval('out("campaign pending");')
        vm.close()
        campaign = self.logpath('campaign').read_text()
        self.assertIn('campaign pending\n', campaign)
        self.assertNotIn('frontend', campaign)

    def test_script_error_flushes_immediately_and_modlog_resets_per_environment(self):
        vm = self.setup_logging()
        source = self.vanilla['script/_lib/lib_mod_loader.lua'].decode().replace('\r\n', '\n')
        vm.eval(source[:source.index('-- load mods here')])
        vm.eval('''
            local original_find = string.find;
            string.find = function(text, pattern, start, plain)
                assert(not plain, "plain string.find is unavailable on this logging path");
                return original_find(text, pattern, start, plain);
            end;
            ModLog("mod message"); script_error("test error", -1, true);
        ''')
        log = self.logpath('campaign').read_text()
        self.assertIn('test error\n', log)
        self.assertIn('mod message\n', log)
        self.assertEqual(Path('lua_mod_log.txt').read_text(), 'mod message\n')
        vm.close()
        vm = self.setup_logging('battle')
        vm.eval(source[:source.index('-- load mods here')])
        vm.eval('ModLog("second environment");')
        vm.close()
        self.assertEqual(Path('lua_mod_log.txt').read_text(), 'second environment\n')

    def test_lua_same_minute_initialization_reuses_vanilla_filename(self):
        vm = self.setup_logging('frontend', '181026_1820')
        vm.eval('out("old frontend");')
        vm.close()
        vm = self.setup_logging('campaign', '181026_1820')
        vm.eval('out("new campaign");')
        vm.close()
        self.assertEqual([p.name for p in Path('.').glob('script_log_*.txt')], ['script_log_181026_1820.txt'])
        contents = Path('script_log_181026_1820.txt').read_text()
        self.assertIn('new campaign', contents)
        self.assertNotIn('old frontend', contents)

    def test_shutdown_drains_all_streams_and_rejects_further_writes(self):
        paths = [self.image.open(i) for i in range(4)]
        for path in paths: self.image.write(path, b'shutdown')
        self.image.call('logging_exit', 0)
        for path in paths:
            self.assertEqual(Path(path.decode()).read_bytes(), b'shutdown')
            self.assertEqual(self.image.write(path, b'late'), 0)
        self.assertIsNone(self.image.open(1))


    def test_bootstrap_compiles_and_unrelated_io_remains_usable(self):
        vm = self.setup_logging()
        vm.eval(exporter.BOOTSTRAP.read_bytes(), execute=False)
        vm.eval('''
            local f = assert(io.open("unrelated.txt", "w"));
            assert(f:write("unrelated")); f:close();
            assert(io.wh3_log_open({}, "123") == nil);
            assert(io.wh3_log_open("campaign", "bad/path") == nil);
            assert(io.wh3_log_write({}, "bad") == false);
        ''')
        self.assertEqual(Path('unrelated.txt').read_text(), 'unrelated')
    def test_native_absence_keeps_stock_file_fallback(self):
        vm = self.vm()
        vm.eval('original_open = io.open; io.wh3_log_open_v2=nil;')
        self.patch(vm)
        vm.eval('''
            assert(io.open == original_open);
            local f=assert(io.open("fallback.txt", "w")); f:write("fallback"); f:close();
            assert(__wh3_native_logging_patch == nil);
        ''')
        self.assertEqual(Path('fallback.txt').read_text(), 'fallback')

    def test_failed_reinitialization_does_not_reuse_old_proxy(self):
        vm = self.setup_logging(patch=False)
        vm.eval('io.wh3_log_open_v2 = function() return nil end;')
        self.patch(vm)
        vm.eval('''
            local f = assert(io.open(__logfile_path, "a"));
            f:write("fallback append"); f:close();
        ''')
        self.assertIn('fallback append', self.logpath('campaign').read_text())

    def test_manifest_asset_is_the_bootstrap(self):
        asset, = self.manifest['assets']
        self.assertEqual(asset['virtual_path'], exporter.BOOTSTRAP_PATH)
        self.assertEqual(asset['sha256'], hashlib.sha256(exporter.BOOTSTRAP.read_bytes()).hexdigest())

    def test_crt_exit_hook_flushes_and_keeps_the_exit_code(self):
        path = self.image.open(1)
        self.image.write(path, b'before exit')
        # The stock function continues: return ebx and drop the frame the replayed prolog built.
        self.image.place('exit_crt', 8, 'mov eax, ecx; add rsp, 0x20; pop rbx; ret')
        stub = self.image.stub('exit_crt_hook')
        self.assertEqual(C.CFUNCTYPE(C.c_uint32, C.c_uint32)(self.image.thunk('mov ecx, edi', stub))(17), 17)
        self.assertEqual(Path(path.decode()).read_bytes(), b'before exit')

    def test_shutdown_hook_flushes_and_keeps_the_arguments(self):
        path = self.image.open(1)
        self.image.write(path, b'before shutdown')
        self.image.place('exit_shutdown', 6, 'lea rax, [rcx + rdx]; pop rdi; ret')
        stub = self.image.stub('exit_shutdown_hook')
        function = C.CFUNCTYPE(C.c_uint64, C.c_uint64, C.c_uint64)(self.image.thunk('mov rcx, rdi; mov rdx, rsi', stub))
        self.assertEqual(function(40, 2), 42)
        self.assertEqual(Path(path.decode()).read_bytes(), b'before shutdown')

    def test_quit_hooks_exit_only_on_the_exit_branch(self):
        # The call's return address (site + 12) and the not-taken branch (site + 13) are one byte apart, so each
        # path gets a mapping of its own.
        for index, code in ((1, 0), (1, 1), (2, 0), (2, 1)):
            with self.subTest(site=index, exit=code):
                image = Image(self.manifest, self.functions, self.fixture)
                path = image.open(1, f'script_log_181026_19{index}{code}.txt'.encode())
                image.write(path, b'quit')
                name = f'exit_quit_{index}'
                site = image.write_at(name + '_hook')
                if code:
                    image.jump_at(site + 12, image.address + site + 0x100)   # where the stock call returns
                    image.place_at(site + 0x100, 'add rsp, 0x28; mov eax, 9; ret')
                else:
                    image.place_at(site + 13, 'add rsp, 0x28; mov eax, 7; ret')
                thunk = image.thunk('mov eax, edi; sub rsp, 0x28', image.stub(name + '_hook'), False)
                self.assertEqual(C.CFUNCTYPE(C.c_uint32, C.c_uint32)(thunk)(code), 9 if code else 7)
                self.assertEqual(Path(path.decode()).read_bytes(), b'quit' if code else b'')
                self.assertEqual(image.write(path, b'late'), 0 if code else 1)
                image.close()

    def test_unwind_matches_compiler_cfi(self):
        unwind = base64.b64decode(next(b for b in self.manifest['blocks'] if b['id'] == 'logging_unwind')['source']['base64'])
        entries = {f['begin']['offset']: (f['end']['offset'], f['unwind']['offset'])
                   for f in self.manifest['runtime_functions'] if f['begin']['block'] == 'logging_code'}
        count = 0
        for frame in re.split(r'(?=^[0-9a-f]+ [0-9a-f]+ [0-9a-f]+ FDE)', self.cfi, flags=re.M):
            m = re.search(r'FDE .*pc=([0-9a-f]+)\.\.([0-9a-f]+)', frame)
            if not m: continue
            start, end = [int(x, 16) - exporter.CODE_BASE for x in m.groups()]
            self.assertEqual(entries[start][0], end)
            at = entries[start][1]
            prolog, operations = unwind[at + 1], unwind[at + 2]
            expected, cfa, location = {}, 8, start
            for line in frame.splitlines():
                m = re.search(r'DW_CFA_advance_loc\d*: \d+ to ([0-9a-f]+)', line)
                if m: location = int(m.group(1), 16) - exporter.CODE_BASE
                if location > start + prolog: break
                m = re.search(r'DW_CFA_def_cfa_offset: (\d+)', line)
                if m: cfa = int(m.group(1))
                m = re.search(r'DW_CFA_offset: r\d+ \((\w+)\) at cfa-(\d+)', line)
                if m: expected[m.group(1)] = int(m.group(2))
            names = ('rax','rcx','rdx','rbx','rsp','rbp','rsi','rdi','r8','r9','r10','r11','r12','r13','r14','r15')
            ops, p, consumed = [], at + 4, 0
            while consumed < operations:
                opcode = unwind[p + 1]; p += 2; consumed += 1
                kind, info = opcode & 15, opcode >> 4
                if kind == 0: ops.append(('push', names[info]))
                elif kind == 2: ops.append(('alloc', info * 8 + 8))
                elif kind == 1:
                    ops.append(('alloc', struct.unpack_from('<H', unwind, p)[0] * 8)); p += 2; consumed += 1
                else: self.fail('Unmodelled unwind opcode')
            actual, allocated = {}, 0
            for kind, value in reversed(ops):
                if kind == 'push':
                    allocated += 8; actual[value] = allocated + 8
                else: allocated += value
            self.assertEqual(allocated + 8, cfa, hex(start))
            self.assertEqual(actual, expected, hex(start))
            count += 1
        self.assertEqual(count, len(self.functions))


if __name__ == '__main__':
    unittest.main(verbosity=2)
