# SPDX-License-Identifier: MIT
"""Unit tests for CrowbarOS's self-hosting developer bootstrap and live-apply tool."""
import contextlib
import inspect
import io
import os
from pathlib import Path
import pty
import re
import shutil
import socket
import subprocess
import sys
import tarfile
import tempfile
import threading
import unittest
from unittest.mock import Mock, patch

import crowbar_dev
import image
import rootfs


class SharedInstallDesktop(unittest.TestCase):
    """`host/image.sh` and `crowbar_dev.py` share `host/install-desktop.sh`."""

    def test_image_sh_calls_install_desktop_for_every_shared_mode(self):
        image_sh = (rootfs.HERE / "host/image.sh").read_text(encoding="utf-8")
        for mode in ("system", "services", "spelling void-apps", "skills", "assets"):
            self.assertIn(f'sh "$REPO_ROOT/base/host/install-desktop.sh" "$R" {mode}', image_sh)
        self.assertIn('sh "$REPO_ROOT/base/host/install-desktop.sh" "$R" helpers opencode', image_sh)
        self.assertLess(
            image_sh.index('install-desktop.sh" "$R" helpers opencode'),
            image_sh.index("crowbar-unlock hash"),
        )
        self.assertLess(
            image_sh.index('install-desktop.sh" "$R" skills'),
            image_sh.index(".crowbar-factory-home.tar"),
        )

    def test_install_desktop_populates_assets_services_skills_and_opencode_in_a_staging_root(self):
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp) / "root"
            (stage / "home/person").mkdir(parents=True)
            fake_opencode = Path(tmp) / "opencode"
            fake_opencode.write_text("#!/bin/sh\necho opencode\n", encoding="utf-8")
            fake_opencode.chmod(0o755)
            fake_license = Path(tmp) / "LICENSE"
            fake_license.write_text("MIT\n", encoding="utf-8")

            env = dict(
                os.environ,
                REPO_ROOT=str(rootfs.ROOT),
                DESKTOP=str(rootfs.HERE / "desktop"),
                PERSON="person",
                PERSON_UID=str(image.PERSON_UID),
                OPENCODE=str(fake_opencode),
                OPENCODE_LICENSE=str(fake_license),
                CROWBAR_SKIP_FC_CACHE="1",
                CROWBAR_SKIP_CHOWN="1",
            )
            subprocess.run(
                [
                    "sh",
                    str(rootfs.HERE / "host/install-desktop.sh"),
                    str(stage),
                    "services",
                    "assets",
                    "skills",
                    "opencode",
                ],
                env=env,
                check=True,
            )

            self.assertTrue((stage / "etc/sv/crowbar-shell/run").is_file())
            self.assertTrue((stage / "etc/sv/crowbar-shell/log/run").is_file())
            self.assertTrue((stage / "etc/sv/crowbar-compositor/finish").is_file())
            self.assertEqual(
                (stage / "etc/runit/runsvdir/default/crowbar-shell").readlink(),
                Path("/etc/sv/crowbar-shell"),
            )
            self.assertTrue((stage / "usr/local/bin/opencode").is_file())
            opener = stage / "usr/local/bin/xdg-open"
            self.assertEqual(opener.read_bytes(), (rootfs.HERE / "desktop/xdg-open").read_bytes())
            self.assertEqual(opener.stat().st_mode & 0o777, 0o755)
            self.assertEqual((stage / "usr/local/bin/crowbar-root-helper").readlink(), Path("crowbar-helpers"))
            self.assertTrue((stage / "usr/share/applications/com.crowbaros.Editor.desktop").is_file())
            self.assertTrue((stage / "usr/share/crowbaros/recipes/ghostty.toml").is_file())
            listed = rootfs.ROOT / "libs/crowbar-actions/system-files"
            shipped = stage / "usr/share/crowbaros/system-files"
            self.assertEqual({path.name for path in shipped.iterdir()}, {path.name for path in listed.iterdir()})
            for rule in shipped.iterdir():
                self.assertEqual(rule.stat().st_mode & 0o777, 0o644)
            base_packages = stage / "usr/share/crowbaros/base-packages"
            self.assertEqual(base_packages.read_text(encoding="utf-8").splitlines(), rootfs.CFG["packages"])
            self.assertEqual(base_packages.stat().st_mode & 0o777, 0o644)
            self.assertTrue((stage / "usr/share/crowbaros-shell/mark.png").is_file())
            self.assertEqual(
                (stage / "home/person/.agents/skills/crowbaros").readlink(),
                Path("/usr/share/crowbaros/skills/crowbaros"),
            )

    @staticmethod
    def path_that_keeps(folder, live):
        """A PATH whose `rm` fails when it is asked to delete `live`."""
        tools = folder / "tools"
        tools.mkdir()
        refusing = tools / "rm"
        refusing.write_text(
            f'#!/bin/sh\nfor word; do [ "$word" != "{live}" ] || exit 1; done\nexec {shutil.which("rm")} "$@"\n',
            encoding="utf-8",
        )
        refusing.chmod(0o755)
        return f"{tools}:{os.environ['PATH']}"

    def test_voids_blender_gets_its_frame_and_file_even_when_started_outside_the_launcher(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            subprocess.run(
                ["sh", rootfs.HERE / "host/install-desktop.sh", root, "assets"],
                env=dict(os.environ, CROWBAR_SKIP_FC_CACHE="1"), check=True,
            )
            wrapper = root / "usr/local/bin/blender"
            program = root / "usr/bin/blender"
            program.parent.mkdir(parents=True)
            if wrapper.is_file():
                wrapper.write_text(wrapper.read_text().replace("/usr/bin/blender", '"$HOME/usr/bin/blender"'))
            env = dict(HOME=tmp, PATH=f"{wrapper.parent}:{program.parent}", XDG_CURRENT_DESKTOP="CrowbarOS:GNOME")
            program.write_text(
                '#!/bin/sh\nprintf "%s\\n" "$XDG_CURRENT_DESKTOP" "$ORIGINAL_XDG_CURRENT_DESKTOP" "$@"\nexit 19\n'
            )
            program.chmod(0o755)
            args = ["Studio light.blend", "--", "*", ""]
            result = subprocess.run(["blender", *args], env=env, capture_output=True, text=True, timeout=5)
            self.assertEqual(result.stdout.splitlines(), ["CrowbarOS:GNOME", "CrowbarOS", *args])
            self.assertEqual(result.returncode, 19)
            program.unlink()
            missing = subprocess.run(["blender"], env=env, capture_output=True, text=True, timeout=5)
            self.assertEqual(missing.returncode, 127)
            self.assertIn("Software", missing.stderr)

    def test_a_skill_in_use_is_replaced_whole(self):
        with tempfile.TemporaryDirectory() as tmp:
            stage, desktop = Path(tmp) / "root", Path(tmp) / "desktop"
            (desktop / "skills/guide/scripts").mkdir(parents=True)
            (desktop / "skills/guide/SKILL.md").write_text("new", encoding="utf-8")
            (desktop / "skills/guide/scripts/run").touch(mode=0o700)
            skills = stage / "usr/share/crowbaros/skills"
            for left in ("guide", ".guide.new", ".guide.old/guide"):
                (skills / left).mkdir(parents=True)
                (skills / left / "gone").touch()
            subprocess.run(
                ["sh", str(rootfs.HERE / "host/install-desktop.sh"), str(stage), "skills"],
                env=dict(os.environ, DESKTOP=str(desktop), PERSON="", CROWBAR_SKIP_CHOWN="1",
                         PATH=self.path_that_keeps(Path(tmp), skills / "guide")),
                check=True,
            )
            modes = {str(path.relative_to(skills)): path.stat().st_mode & 0o777 for path in skills.rglob("*")}
            self.assertEqual(
                modes,
                {"guide": 0o755, "guide/SKILL.md": 0o644, "guide/scripts": 0o755, "guide/scripts/run": 0o644},
            )

    def test_the_names_of_void_s_apps_replace_the_last_ones_whole_with_their_licences(self):
        with tempfile.TemporaryDirectory() as tmp:
            names, stage = Path(tmp) / "names", Path(tmp) / "root"
            for part in ("icons/krita.png", "licenses/krita/COPYING", "README", "SOURCES.tsv", "apps.json", "build.json"):
                (names / part).parent.mkdir(parents=True, exist_ok=True)
                (names / part).write_text(part, encoding="utf-8")
            (names / "icons").chmod(0o700)
            (names / "apps.json").chmod(0o600)
            (names / "icons/krita.png").chmod(0o755)
            shipped = stage / "usr/share/crowbaros/void-apps"
            for left in ("void-apps/icons", ".void-apps.new/icons", ".void-apps.old/void-apps"):
                (shipped.parent / left).mkdir(parents=True)
                (shipped.parent / left / "gone.png").touch()
            subprocess.run(
                ["sh", str(rootfs.HERE / "host/install-desktop.sh"), str(stage), "void-apps"],
                env=dict(os.environ, VOID_APPS=str(names), PATH=self.path_that_keeps(Path(tmp), shipped)),
                check=True,
            )
            self.assertEqual(
                {str(path.relative_to(shipped)) for path in shipped.rglob("*") if path.is_file()},
                {"icons/krita.png", "licenses/krita/COPYING", "README", "SOURCES.tsv", "apps.json"},
            )
            self.assertEqual([path.name for path in shipped.parent.iterdir()], ["void-apps"])
            for path in (shipped, *shipped.rglob("*")):
                self.assertEqual(path.stat().st_mode & 0o777, 0o755 if path.is_dir() else 0o644, path)
        reader = (rootfs.ROOT / "libs/crowbar-actions/src/vendor_apps/catalog/void_apps.rs").read_text(encoding="utf-8")
        self.assertIn('pub const VOID_APPS: &str = "/usr/share/crowbaros/void-apps";', reader)


    def list_base_apps(self, root):
        return subprocess.run(
            ["sh", str(rootfs.HERE / "host/install-desktop.sh"), str(root), "base-apps"],
            capture_output=True, text=True,
        )

    def test_the_image_lists_the_launcher_entries_it_comes_with_and_a_running_system_never_does(self):
        with tempfile.TemporaryDirectory() as tmp:
            stage = Path(tmp)
            for entry in ("share/applications/foot.desktop", "share/applications/kde4/old.desktop",
                          "share/applications/mimeinfo.cache", "local/share/applications/foot.desktop"):
                (stage / "usr" / entry).parent.mkdir(parents=True, exist_ok=True)
                (stage / "usr" / entry).touch()
            (stage / "usr/share/applications/linked.desktop").symlink_to("foot.desktop")
            self.assertEqual(self.list_base_apps(stage).returncode, 0)
            listed = stage / "usr/share/crowbaros/base-apps"
            self.assertEqual(listed.read_text(encoding="utf-8").splitlines(),
                             ["foot.desktop", "kde4-old.desktop", "linked.desktop"])
            self.assertEqual(listed.stat().st_mode & 0o777, 0o644)
            linked = stage / "linked-root"
            linked.symlink_to("/")
            for root in ("/", "//", "/.", "/usr/..", linked):
                refused = self.list_base_apps(root)
                self.assertEqual(refused.returncode, 2, root)
                self.assertIn("a running system", refused.stderr, root)
        image_sh = (rootfs.HERE / "host/image.sh").read_text(encoding="utf-8")
        last = image_sh.rindex("install-desktop.sh")
        self.assertTrue(image_sh[last:].startswith('install-desktop.sh" "$R" assets base-apps\n'))


class SystemServices(unittest.TestCase):
    """The system services an image enables are the ones a live apply offers a machine."""

    ENABLED = "etc/runit/runsvdir/default"
    OFFERED = "var/lib/crowbaros/offered-services"

    def setUp(self):
        tmp = tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.tmp = Path(tmp.name)
        script = (rootfs.HERE / "host/install-desktop.sh").read_text(encoding="utf-8")
        self.listed = set(re.search(r'^SYSTEM_SERVICES="(.*)"$', script, re.M)[1].split())

    def root(self, name, packages=None):
        root = self.tmp / name
        for service in self.listed if packages is None else packages:
            (root / "etc/sv" / service).mkdir(parents=True)
        (root / self.ENABLED).mkdir(parents=True)
        return root

    def install(self, root, mode="services", required=False, check=True):
        tools = self.tmp / "tools"
        tools.mkdir(exist_ok=True)
        (tools / "chroot").write_text("#!/bin/sh\n", encoding="utf-8")
        (tools / "chroot").chmod(0o755)
        env = dict(os.environ, REPO_ROOT=str(rootfs.ROOT), DESKTOP=str(rootfs.HERE / "desktop"),
                   PATH=f"{tools}:{os.environ['PATH']}")
        env.pop("REQUIRE_SERVICES", None)
        if required:
            env["REQUIRE_SERVICES"] = "1"
        return subprocess.run(
            ["sh", str(rootfs.HERE / "host/install-desktop.sh"), str(root), mode],
            env=env, check=check, capture_output=True, text=True,
        )

    def image(self, name, packages=None, check=True):
        root = self.root(name, packages)
        (root / self.OFFERED).parent.mkdir(parents=True)
        (root / self.OFFERED).touch()
        result = self.install(root, required=True, check=check)
        return root if check else result

    def enabled(self, root):
        return {link.name for link in (root / self.ENABLED).iterdir()
                if not link.name.startswith("crowbar-")}

    def test_the_image_enables_services_only_through_the_script_an_apply_runs(self):
        image_sh = (rootfs.HERE / "host/image.sh").read_text(encoding="utf-8")
        self.assertNotIn("/etc/sv", image_sh)
        self.assertEqual(
            [line for line in image_sh.splitlines() if "runsvdir" in line or "/var/service" in line],
            ['rm -f "$R/etc/runit/runsvdir/default/agetty-tty2"'],
        )
        record = f'install -D -m 644 /dev/null "$R/{self.OFFERED}"'
        services = 'REQUIRE_SERVICES=1 sh "$REPO_ROOT/base/host/install-desktop.sh" "$R" services'
        self.assertLess(image_sh.index(record), image_sh.index(services))

    def test_an_image_enables_and_records_every_listed_service(self):
        root = self.image("image")
        self.assertEqual(self.enabled(root), self.listed)
        self.assertEqual(set((root / self.OFFERED).read_text().split()), self.listed)
        for service in self.listed:
            self.assertEqual((root / self.ENABLED / service).readlink(), Path("/etc/sv") / service)

    def test_remote_control_is_available_to_the_person_without_a_network_configuration(self):
        root = self.image("remote")
        self.assertEqual(image.PROGRAMS["crowbar-remote"], "lever/remote")
        service = root / "etc/sv/crowbar-remote"
        run = service / "run"
        self.assertTrue(os.access(run, os.X_OK))
        self.assertTrue(os.access(service / "log/run", os.X_OK))
        script = run.read_text()
        self.assertIn(f"PERSON_UID={image.PERSON_UID}\n", script)
        self.assertIn('exec chpst -u "$PERSON:', script)
        self.assertIn("/usr/local/bin/crowbar-launcher as-app", script)
        self.assertTrue(script.rstrip().endswith("/usr/local/bin/crowbar-remote"))
        enabled = root / self.ENABLED / "crowbar-remote"
        self.assertEqual(enabled.readlink(), Path("/etc/sv/crowbar-remote"))
        self.assertNotIn("tailscale", script)

    def test_an_image_without_a_listed_services_package_is_not_built(self):
        result = self.image("lacking", self.listed - {"nanoklogd"}, check=False)
        self.assertNotEqual(result.returncode, 0)
        self.assertIn("nanoklogd: not turned on", result.stderr)

    def test_only_the_services_mode_enables_anything(self):
        root = self.root("system")
        self.install(root, "system")
        self.assertEqual(list((root / self.ENABLED).iterdir()), [])
        script = (rootfs.HERE / "host/install-desktop.sh").read_text(encoding="utf-8")
        self.assertEqual(script.count("runsvdir"), 1)
        self.assertNotIn("/var/service", script)
        self.assertEqual(script.count("enable_system_services"), 2)
        body = script[script.index("install_services() {"):script.index("install_helpers() {")]
        self.assertEqual(script.count("$SV"), body.count("$SV"))

    def test_an_apply_enables_a_service_new_to_the_machine_and_leaves_off_one_turned_off(self):
        ordered = sorted(self.listed)
        for turned_off in (set(ordered[::2]), set(ordered[1::2])):
            with self.subTest(turned_off=turned_off):
                root = self.image("-".join(sorted(turned_off)))
                for service in self.listed:
                    (root / self.ENABLED / service).unlink()
                (root / self.OFFERED).write_text("".join(f"{s}\n" for s in sorted(turned_off)))
                self.install(root)
                self.assertEqual(self.enabled(root), self.listed - turned_off)
                self.assertEqual(sorted((root / self.OFFERED).read_text().split()), ordered)

    def test_a_machine_from_before_the_record_gets_what_came_after_it_and_never_sshd(self):
        older = {"agetty-ttyS0", "dhcpcd", "sshd", "socklog-unix", "nanoklogd", "dbus", "iwd", "bluetoothd", "seatd"}
        newer = self.listed - older
        self.assertLessEqual(older, self.listed)
        self.assertIn("chronyd", newer)
        for name, kept in (("untouched", older), ("no-ssh", older - {"sshd", "agetty-ttyS0"}), ("none", set())):
            with self.subTest(name):
                root = self.root(name)
                for service in kept:
                    (root / self.ENABLED / service).symlink_to(f"/etc/sv/{service}")
                for _ in range(2):
                    self.install(root)
                    self.assertEqual(self.enabled(root), kept | newer)

    def test_a_down_file_and_a_link_of_the_persons_own_stay(self):
        root = self.image("own")
        down = root / "etc/sv/chronyd/down"
        down.touch()
        link = root / self.ENABLED / "iwd"
        link.unlink()
        link.symlink_to("/etc/sv/my-iwd")
        self.install(root)
        self.assertTrue(down.exists())
        self.assertEqual(link.readlink(), Path("/etc/sv/my-iwd"))

    def test_a_service_whose_package_is_missing_waits_for_it(self):
        root = self.root("missing", self.listed - {"chronyd"})
        self.assertIn("chronyd: not turned on", self.install(root).stderr)
        self.assertNotIn("chronyd", self.enabled(root))
        (root / "etc/sv/chronyd").mkdir()
        self.install(root)
        self.assertIn("chronyd", self.enabled(root))

    def test_the_time_zone_is_utc_only_where_there_is_none(self):
        root = self.root("zone")
        localtime = root / "etc/localtime"
        self.install(root, "system")
        self.assertEqual(localtime.readlink(), Path("/usr/share/zoneinfo/UTC"))
        localtime.unlink()
        localtime.symlink_to("/usr/share/zoneinfo/Asia/Tokyo")
        self.install(root, "system")
        self.assertEqual(localtime.readlink(), Path("/usr/share/zoneinfo/Asia/Tokyo"))
        localtime.unlink()
        localtime.write_bytes(b"TZif")
        self.install(root, "system")
        self.assertEqual(localtime.read_bytes(), b"TZif")


class TargetResolutionAndClassification(unittest.TestCase):
    def test_resolve_targets_accepts_programs_projects_short_names_and_layers(self):
        progs, layers = crowbar_dev.resolve_targets(
            ["shell", "crowbar-lever", "apps/editor", "assets", "packages"]
        )
        self.assertEqual(
            progs,
            {
                "crowbaros-shell": "apps/shell",
                "crowbar-lever": "lever",
                "crowbaros-editor": "apps/editor",
            },
        )
        self.assertEqual(layers, ["assets", "packages"])

    def test_resolve_targets_excludes_lab_programs_by_project_unless_requested(self):
        progs, _ = crowbar_dev.resolve_targets(["lever"])
        self.assertEqual(progs, {"crowbar-lever": "lever"})
        with_lab, _ = crowbar_dev.resolve_targets(["lever"], include_lab=True)
        self.assertIn("crowbar-tree-driver", with_lab)
        probe, _ = crowbar_dev.resolve_targets(["probe"], include_lab=True)
        self.assertEqual(probe, {"crowbar-probe": "compositor/probe"})

    def test_resolve_targets_rejects_unknown_name(self):
        with self.assertRaises(SystemExit):
            crowbar_dev.resolve_targets(["does-not-exist"])

    def test_classify_changed_paths_tracks_workspace_reverse_dependencies(self):
        progs, layers = crowbar_dev.classify_changed_paths(
            rootfs.ROOT, ["libs/crowbar-theme/src/example.rs"]
        )
        self.assertIn("crowbaros-shell", progs)
        self.assertIn("crowbaros-theme-studio", progs)
        self.assertIn("crowbar", progs)
        self.assertNotIn("crowbar-compositor", progs)
        self.assertEqual(layers, [])

    def test_classify_changed_paths_tracks_compositor_and_wire_changes(self):
        comp_only, layers = crowbar_dev.classify_changed_paths(
            rootfs.ROOT, ["compositor/src/example.rs"]
        )
        self.assertEqual(comp_only, {"crowbar-compositor": "compositor"})
        self.assertEqual(layers, [])

        wire_change, _ = crowbar_dev.classify_changed_paths(
            rootfs.ROOT, ["compositor/wire/src/example.rs"]
        )
        self.assertIn("crowbar-compositor", wire_change)
        self.assertIn("crowbar-lever", wire_change)
        self.assertIn("crowbar", wire_change)

    def test_the_app_tree_protocol_builds_both_ends(self):
        progs, _ = crowbar_dev.classify_changed_paths(
            rootfs.ROOT, ["compositor/protocols/crowbar-app-tree-v1.xml"]
        )
        self.assertIn("crowbar-compositor", progs)
        self.assertIn("crowbar-lever", progs)
        self.assertIn("crowbaros-calc", progs)

    def test_workspace_dependencies_build_services_and_interfaces(self):
        for path in (".cargo/config.toml", "Cargo.toml", "Cargo.lock"):
            with self.subTest(path=path):
                progs, layers = crowbar_dev.classify_changed_paths(rootfs.ROOT, [path])
                self.assertTrue({"crowbar-notify", "crowbar-lever", "crowbar", "crowbaros-shell"} <= set(progs))
                self.assertNotIn("crowbar-compositor", progs)
                self.assertEqual(layers, [])

    def test_workspace_builds_take_the_repositorys_cargo_settings_wherever_they_start(self):
        with (
            patch.object(crowbar_dev.image, "rust_toolchain", return_value=Path("/rust")),
            patch.object(crowbar_dev, "build_env", return_value={}),
            patch.object(crowbar_dev.rootfs, "run") as run,
        ):
            crowbar_dev.build_programs_native(rootfs.ROOT, {"crowbar-lever": "lever"}, run_tests=True)
        cargo = [call.args for call in run.call_args_list if "/rust/bin/cargo" in call.args]
        self.assertEqual(len(cargo), 2)
        for command in cargo:
            self.assertEqual(command[command.index("--config") + 1], str(rootfs.ROOT / ".cargo/config.toml"))

    def test_gpui_preparation_builds_interfaces_without_services(self):
        progs, layers = crowbar_dev.classify_changed_paths(
            rootfs.ROOT, ["third_party/gpui/packaging/prepare-gpui.py"]
        )
        self.assertIn("crowbaros-shell", progs)
        self.assertNotIn("crowbar-notify", progs)
        self.assertNotIn("crowbar-lever", progs)
        self.assertEqual(layers, [])

    def test_classify_changed_paths_maps_layers_and_ignores_docs(self):
        progs, layers = crowbar_dev.classify_changed_paths(
            rootfs.ROOT,
            [
                "docs/VISION.md",
                "README.md",
                "base/desktop/shell-run",
                "base/system/sysctl.conf",
                "base/desktop/skills/crowbaros/SKILL.md",
                "base/desktop/foot.ini",
                "base/config.json",
            ],
        )
        self.assertEqual(progs, {})
        self.assertEqual(
            set(layers),
            {"services", "system", "skills", "assets", "packages", "opencode", "spelling", "void-apps"},
        )

    def test_a_change_of_the_install_script_brings_every_layer_it_installs(self):
        _, layers = crowbar_dev.classify_changed_paths(rootfs.ROOT, ["base/host/install-desktop.sh"])
        self.assertEqual(set(layers), set(crowbar_dev.LAYERS) - {"packages"})

    def test_a_change_of_base_s_packages_brings_the_list_of_them_too(self):
        _, layers = crowbar_dev.classify_changed_paths(rootfs.ROOT, ["base/config.json"])
        self.assertIn("packages", layers)
        self.assertIn("assets", layers)

    def test_a_recipe_and_the_list_of_its_system_files_come_together(self):
        for path in ("recipes/1password.toml", "system-files/1password.json"):
            _, layers = crowbar_dev.classify_changed_paths(rootfs.ROOT, [f"libs/crowbar-actions/{path}"])
            self.assertEqual(layers, ["assets"])


class RestartPartitioningAndSnapshots(unittest.TestCase):
    def test_disruptive_services_are_staged_by_default_and_restarted_with_flag(self):
        progs = {"crowbar-compositor": "compositor", "crowbaros-shell": "apps/shell"}
        default = crowbar_dev.partition_restarts(progs, [], restart_now=False)
        self.assertEqual(default["immediate"], ["crowbar-shell"])
        self.assertEqual(default["staged"], ["crowbar-compositor"])

        forced = crowbar_dev.partition_restarts(progs, [], restart_now=True)
        self.assertEqual(forced["immediate"], ["crowbar-compositor", "crowbar-shell"])
        self.assertEqual(forced["staged"], [])

    def test_root_helper_is_restarted_detached_and_lever_uses_watchdog_in_thread(self):
        progs = {"crowbar-helpers": "base/helpers", "crowbar-lever": "lever"}
        in_thread = crowbar_dev.partition_restarts(progs, [], caller_thread_id="t-0123456789ab")
        self.assertEqual(in_thread["detached"], ["crowbar-root-helper"])
        self.assertTrue(in_thread["lever_watchdog"])
        self.assertNotIn("crowbar-lever", in_thread["immediate"])
        self.assertIn("crowbar-unlock", in_thread["immediate"])

        outside = crowbar_dev.partition_restarts(progs, [], caller_thread_id=None)
        self.assertFalse(outside["lever_watchdog"])
        self.assertIn("crowbar-lever", outside["immediate"])

    def test_services_layer_includes_every_installed_service(self):
        plan = crowbar_dev.partition_restarts({}, ["services"], restart_now=False)
        all_planned = set(plan["immediate"]) | set(plan["detached"]) | set(plan["staged"])
        self.assertIn("crowbar-pipewire", plan["staged"])
        self.assertIn("crowbar-apps", plan["staged"])
        self.assertIn("crowbar-compositor", plan["staged"])
        self.assertIn("crowbar-launcher", plan["staged"])
        self.assertEqual(len(all_planned), 15)

        forced = crowbar_dev.partition_restarts({}, ["services"], restart_now=True)
        self.assertIn("crowbar-pipewire", forced["immediate"])
        self.assertIn("crowbar-apps", forced["immediate"])

    def test_a_live_apply_of_the_services_makes_the_groups_and_accounts_an_older_image_lacks(self):
        for present in (True, False):
            calls = []

            def run(argv, **_):
                calls.append(argv)
                return Mock(returncode=0 if present or argv[0] != "getent" else 2)

            with patch.object(crowbar_dev.subprocess, "run", run):
                crowbar_dev.ensure_service_groups()
            made = [argv for argv in calls if argv[0] == "groupadd"]
            self.assertEqual(made, [] if present else [["groupadd", "-r", "crowbar-recorder"]])
            made = [argv for argv in calls if argv[0] == "useradd"]
            self.assertEqual(made, [] if present else [
                ["useradd", "-r", "-M", "-d", "/var/empty", "-s", "/usr/bin/nologin", "crowbar-identity"]])
        root = inspect.getsource(crowbar_dev.run_apply_root)
        self.assertLess(root.index("ensure_service_groups()"), root.index("install-desktop.sh"))

    def test_the_packages_it_installs_are_marked_as_chosen(self):
        with patch.object(crowbar_dev.subprocess, "run") as run:
            crowbar_dev.install_packages(["tree", "nss"])
        self.assertEqual(
            [call.args[0] for call in run.call_args_list],
            [["xbps-install", "-Sy", "tree", "nss"], ["xbps-pkgdb", "-m", "manual", "tree", "nss"]],
        )
        for installs in (crowbar_dev.run_apply_root, crowbar_dev.run_setup_root):
            source = inspect.getsource(installs)
            self.assertIn("install_packages(packages)", source)
            self.assertNotIn("xbps-install", source)

    def test_needs_snapshot_only_for_disruptive_or_system_changes(self):
        self.assertFalse(crowbar_dev.needs_snapshot({"crowbaros-shell": "apps/shell"}, ["assets", "skills"]))
        self.assertFalse(crowbar_dev.needs_snapshot({"crowbaros-editor": "apps/editor"}, []))
        self.assertTrue(crowbar_dev.needs_snapshot({"crowbar-compositor": "compositor"}, []))
        self.assertTrue(crowbar_dev.needs_snapshot({"crowbar-helpers": "base/helpers"}, []))
        self.assertTrue(crowbar_dev.needs_snapshot({}, ["services"]))
        self.assertTrue(crowbar_dev.needs_snapshot({}, ["system"]))
        self.assertTrue(crowbar_dev.needs_snapshot({}, ["packages"]))


class LeverCgroupAndStatusParsing(unittest.TestCase):
    def test_detect_lever_thread_matches_cgroup_v2_contract(self):
        self.assertEqual(
            crowbar_dev.detect_lever_thread("0::/crowbar-lever/threads/t-0123456789ab\n"),
            "t-0123456789ab",
        )
        self.assertEqual(
            crowbar_dev.detect_lever_thread("0::/crowbar-lever/threads/t-abcdef012345/child\n"),
            "t-abcdef012345",
        )
        self.assertEqual(
            crowbar_dev.detect_lever_thread("0::/crowbar-lever/threads/t-deadbeef0001 (deleted)\n"),
            "t-deadbeef0001",
        )
        self.assertEqual(
            crowbar_dev.detect_lever_thread("0::/crowbar-lever/threads/.projects/p-book/t-0123456789ab/job\n"),
            "t-0123456789ab",
        )
        self.assertIsNone(crowbar_dev.detect_lever_thread("0::/crowbar-lever/threads/.projects/p-book\n"))
        self.assertIsNone(crowbar_dev.detect_lever_thread("0::/crowbar-lever/threads/.projects/../t-bad\n"))
        self.assertIsNone(crowbar_dev.detect_lever_thread("0::/user/crowbar-lever/threads/t-other\n"))
        self.assertIsNone(crowbar_dev.detect_lever_thread("0::/crowbar-lever/lever\n"))
        self.assertIsNone(crowbar_dev.detect_lever_thread("0::/crowbar-lever/threads/.probe-42\n"))
        self.assertIsNone(crowbar_dev.detect_lever_thread("0::/user.slice/session-1.scope\n"))

    def test_parse_lever_working_threads(self):
        sample = (
            "Lever 0.1.0: OpenCode (running).\n"
            "New threads start in ask-first.\n"
            "Working: t-111111111111, t-222222222222.\n"
            "Waiting for you: t-333333333333.\n"
        )
        self.assertEqual(
            crowbar_dev.parse_lever_working_threads(sample),
            {"t-111111111111", "t-222222222222"},
        )
        self.assertEqual(crowbar_dev.parse_lever_working_threads("Lever 0.1.0: OpenCode (idle).\n"), set())

    def test_parse_sv_status(self):
        self.assertEqual(
            crowbar_dev.parse_sv_status("run: /var/service/crowbar-shell: (pid 1234) 42s; run: log: (pid 99) 100s\n"),
            ("run", 1234, 42),
        )
        self.assertEqual(
            crowbar_dev.parse_sv_status("down: /var/service/crowbar-shell: 3s, normally up\n"),
            ("down", None, 3),
        )
        self.assertEqual(
            crowbar_dev.parse_sv_status("finish: /var/service/crowbar-shell: (pid 55) 0s\n"),
            ("finish", 55, 0),
        )


class RootHelperFraming(unittest.TestCase):
    def _serve(self, sock_path, handler):
        server = socket.socket(socket.AF_UNIX, socket.SOCK_STREAM)
        server.bind(str(sock_path))
        server.listen(1)

        def target():
            try:
                conn, _ = server.accept()
                with conn:
                    handler(conn)
            finally:
                server.close()

        thread = threading.Thread(target=target, daemon=True)
        thread.start()
        return thread

    def test_batch_request_streams_output_and_handles_password_prompt(self):
        with tempfile.TemporaryDirectory() as tmp:
            sock_path = Path(tmp) / "root-helper.sock"
            seen = {}

            def handler(conn):
                seen["handshake"] = crowbar_dev.read_frame(conn)
                crowbar_dev.write_frame(conn, {"version": 1})
                seen["request"] = crowbar_dev.read_frame(conn)
                crowbar_dev.write_frame(
                    conn,
                    {"reply": "password", "act": "Run command", "account": "alice", "wrong": False},
                )
                seen["password"] = crowbar_dev.read_frame(conn)
                crowbar_dev.write_frame(conn, {"reply": "running"})
                crowbar_dev.write_frame(conn, {"reply": "output", "stream": "stdout", "text": "installed\n"})
                crowbar_dev.write_frame(conn, {"reply": "output", "stream": "stderr", "text": "note\n"})
                crowbar_dev.write_frame(conn, {"reply": "ok", "result": {"status": "ok"}})

            thread = self._serve(sock_path, handler)
            out, err = io.StringIO(), io.StringIO()
            req = {
                "op": "batch",
                "acts": [
                    {"kind": "action", "thing": "snapshots", "act": "create", "args": {"label": "dev-apply-1"}},
                    {"kind": "command", "argv": ["/usr/bin/true"], "cwd": "/"},
                ],
            }
            ok, code, result = crowbar_dev.run_via_root_helper(
                sock_path,
                req,
                password_fn=lambda account, act, wrong: "s3cret",
                stdout=out,
                stderr=err,
            )
            thread.join(timeout=5)
            self.assertTrue(ok)
            self.assertEqual(code, "ok")
            self.assertEqual(result, {"status": "ok"})
            self.assertEqual(seen["handshake"], {"version": 1})
            self.assertEqual(seen["request"], req)
            self.assertEqual(seen["password"], {"op": "password", "hex": b"s3cret".hex()})
            self.assertEqual(out.getvalue(), "installed\n")
            self.assertEqual(err.getvalue(), "note\n")

    def test_refusal_returns_false_with_error_code(self):
        with tempfile.TemporaryDirectory() as tmp:
            sock_path = Path(tmp) / "root-helper.sock"

            def handler(conn):
                crowbar_dev.read_frame(conn)
                crowbar_dev.write_frame(conn, {"version": 1})
                crowbar_dev.read_frame(conn)
                crowbar_dev.write_frame(
                    conn,
                    {"reply": "error", "code": "permission-denied", "message": "Person said no"},
                )

            thread = self._serve(sock_path, handler)
            ok, code, message = crowbar_dev.run_via_root_helper(
                sock_path,
                {"op": "act", "act": {"kind": "command", "argv": ["/usr/bin/true"], "cwd": "/"}},
            )
            thread.join(timeout=5)
            self.assertFalse(ok)
            self.assertEqual(code, "permission-denied")
            self.assertEqual(message, "Person said no")

    def test_status_reply_returns_true_with_payload(self):
        with tempfile.TemporaryDirectory() as tmp:
            sock_path = Path(tmp) / "root-helper.sock"

            def handler(conn):
                crowbar_dev.read_frame(conn)
                crowbar_dev.write_frame(conn, {"version": 1})
                crowbar_dev.read_frame(conn)
                crowbar_dev.write_frame(
                    conn,
                    {"reply": "status", "version": 1, "caller": {"kind": "person"}},
                )

            thread = self._serve(sock_path, handler)
            ok, code, payload = crowbar_dev.run_via_root_helper(sock_path, {"op": "status"})
            thread.join(timeout=5)
            self.assertTrue(ok)
            self.assertEqual(code, "status")
            self.assertEqual(payload["version"], 1)


class SnapshotBeforeRootCommand(unittest.TestCase):
    """A root command that needs a snapshot runs only once that was taken."""

    LABEL = "dev-apply-1"
    COMMAND = ["/usr/bin/install-everything"]

    def _elevate(self, route, label=LABEL, installed=True, terminal=True, create_status=0):
        """Run `elevate_command` on `route`; return the programs run and the exit message."""
        ran = []

        def fake_run(argv, **kwargs):
            argv = list(argv)
            self.assertEqual(argv[0] == "sudo", route != "root")
            argv = argv[1:] if argv[0] == "sudo" else argv
            ran.append(argv)
            if argv[1:2] == ["create"]:
                self.assertEqual(kwargs, {"check": False})
                return subprocess.CompletedProcess(argv, create_status)
            return subprocess.CompletedProcess(argv, 0)

        with tempfile.TemporaryDirectory() as tmp:
            cli = Path(tmp) / "crowbar-snapshots"
            if installed:
                cli.touch()
            sock_path = Path(tmp) / "root-helper.sock"
            if route == "helper away":
                with socket.socket(socket.AF_UNIX, socket.SOCK_STREAM) as abandoned:
                    abandoned.bind(str(sock_path))
            message = None
            with (
                patch.object(crowbar_dev, "SNAPSHOTS_CLI", cli),
                patch.object(crowbar_dev, "has_terminal", return_value=terminal),
                patch.object(crowbar_dev, "root_helper_socket", return_value=sock_path),
                patch("os.geteuid", return_value=0 if route == "root" else 1003),
                patch("subprocess.run", side_effect=fake_run),
                patch("sys.stdout", io.StringIO()),
                patch("sys.stderr", io.StringIO()),
            ):
                try:
                    crowbar_dev.elevate_command(self.COMMAND, cwd="/", snapshot_label=label)
                except SystemExit as stopped:
                    message = str(stopped)
        return ran, message

    def test_no_snapshot_stops_before_the_command_on_every_route(self):
        failures = {
            "not installed": {"installed": False},
            "terminal": {"terminal": False},
            "status 1": {"create_status": 1},
            "cancelled": {"create_status": 3},
        }
        for route in ("root", "sudo", "helper away"):
            for reason, world in failures.items():
                with self.subTest(route=route, reason=reason):
                    ran, message = self._elevate(route, **world)
                    self.assertNotIn(self.COMMAND, ran)
                    self.assertIsNotNone(message)
                    self.assertIn(reason, message)
                    self.assertIn("--no-snapshot", message)
                    self.assertEqual(len(ran), 1 if "create_status" in world else 0)

    def test_the_command_runs_last_once_the_snapshot_was_taken(self):
        for route in ("root", "sudo", "helper away"):
            with self.subTest(route=route):
                ran, message = self._elevate(route)
                self.assertIsNone(message)
                self.assertEqual([argv[1:] for argv in ran[:-1]], [["create", self.LABEL]])
                self.assertEqual(ran[-1], self.COMMAND)

    def test_without_a_label_only_the_command_runs(self):
        for route in ("root", "sudo", "helper away"):
            with self.subTest(route=route):
                ran, message = self._elevate(route, label=None, installed=False, terminal=False)
                self.assertIsNone(message)
                self.assertEqual(ran, [self.COMMAND])

    def test_apply_builds_with_no_terminal_only_when_the_root_helper_can_ask(self):
        args = crowbar_dev.build_parser().parse_args(["apply", "services"])
        for uid, helper in ((0, False), (0, True), (1003, False), (1003, True)):
            with self.subTest(uid=uid, helper=helper), tempfile.TemporaryDirectory() as tmp:
                cli = Path(tmp) / "crowbar-snapshots"
                cli.touch()
                sock_path = Path(tmp) / "root-helper.sock"
                if helper:
                    sock_path.touch()
                message = None
                with (
                    patch.object(crowbar_dev, "SNAPSHOTS_CLI", cli),
                    patch.object(crowbar_dev, "has_terminal", return_value=False),
                    patch.object(crowbar_dev, "root_helper_socket", return_value=sock_path),
                    patch("os.geteuid", return_value=uid),
                    patch.object(crowbar_dev, "build_programs_native", return_value={}) as build,
                    patch.object(crowbar_dev, "elevate_command") as elevate,
                    patch("sys.stdout", io.StringIO()),
                ):
                    try:
                        crowbar_dev.cmd_apply(args)
                    except SystemExit as stopped:
                        message = str(stopped)
                goes_on = uid != 0 and helper
                self.assertEqual(build.called, goes_on)
                self.assertEqual(elevate.called, goes_on)
                if goes_on:
                    self.assertIsNone(message)
                    self.assertTrue(elevate.call_args.kwargs["snapshot_label"])
                else:
                    self.assertIn("--no-snapshot", message)

    def test_root_helper_gets_the_snapshot_first_and_its_refusal_stops(self):
        refusal = (False, "io-error", "Batch failed at act 1 of 2: btrfs")
        with (
            tempfile.NamedTemporaryFile() as sock_path,
            patch("os.geteuid", return_value=1003),
            patch.object(crowbar_dev, "root_helper_socket", return_value=Path(sock_path.name)),
            patch.object(crowbar_dev, "run_via_root_helper", return_value=refusal) as helper,
            patch("subprocess.run") as run,
        ):
            with self.assertRaises(SystemExit):
                crowbar_dev.elevate_command(self.COMMAND, cwd="/", snapshot_label=self.LABEL)
        acts = helper.call_args.args[1]["acts"]
        self.assertEqual([act["kind"] for act in acts], ["action", "command"])
        self.assertEqual((acts[0]["thing"], acts[0]["act"]), ("snapshots", "create"))
        self.assertEqual(acts[0]["args"], {"label": self.LABEL})
        run.assert_not_called()

    def test_has_terminal_tells_whether_there_is_a_controlling_terminal(self):
        script = f"import sys; sys.path.insert(0, {str(rootfs.HERE)!r}); import crowbar_dev; print(crowbar_dev.has_terminal())"
        result = subprocess.run(
            [sys.executable, "-c", script], start_new_session=True, capture_output=True, text=True, check=True
        )
        self.assertEqual(result.stdout.strip(), "False")
        pid, terminal = pty.fork()
        if pid == 0:
            os.execv(sys.executable, [sys.executable, "-c", script])
        shown = b""
        with contextlib.suppress(OSError):
            while chunk := os.read(terminal, 1024):
                shown += chunk
        os.close(terminal)
        os.waitpid(pid, 0)
        self.assertEqual(shown.decode().strip(), "True")


class AtomicInstallAndAutoRollback(unittest.TestCase):
    def test_atomic_install_keeps_orig_once_and_updates_prev_each_swap(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bin_dir = root / "bin"
            store = root / "store"
            bin_dir.mkdir()
            (bin_dir / "crowbaros-shell").write_bytes(b"v0-image")

            v1 = root / "v1"
            v1.write_bytes(b"v1-build")
            crowbar_dev.atomic_install_binary(v1, "crowbaros-shell", bin_dir=bin_dir, store=store, check_ldd=False)
            self.assertEqual((bin_dir / "crowbaros-shell").read_bytes(), b"v1-build")
            self.assertEqual((store / "orig/crowbaros-shell").read_bytes(), b"v0-image")
            self.assertEqual((store / "prev/crowbaros-shell").read_bytes(), b"v0-image")

            v2 = root / "v2"
            v2.write_bytes(b"v2-build")
            crowbar_dev.atomic_install_binary(v2, "crowbaros-shell", bin_dir=bin_dir, store=store, check_ldd=False)
            self.assertEqual((bin_dir / "crowbaros-shell").read_bytes(), b"v2-build")
            self.assertEqual((store / "orig/crowbaros-shell").read_bytes(), b"v0-image")
            self.assertEqual((store / "prev/crowbaros-shell").read_bytes(), b"v1-build")

    def test_atomic_install_refuses_binary_with_missing_shared_library(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bin_dir = root / "bin"
            store = root / "store"
            bin_dir.mkdir()
            (bin_dir / "crowbaros-shell").write_bytes(b"good")
            bad = root / "bad"
            bad.write_bytes(b"broken")

            missing = subprocess.CompletedProcess(
                ["ldd"], 0, stdout="\tlibmissing.so.1 => not found\n", stderr=""
            )
            with patch("subprocess.run", return_value=missing):
                with self.assertRaises(RuntimeError) as err:
                    crowbar_dev.atomic_install_binary(bad, "crowbaros-shell", bin_dir=bin_dir, store=store, check_ldd=True)
            self.assertIn("libmissing.so.1", str(err.exception))
            self.assertEqual((bin_dir / "crowbaros-shell").read_bytes(), b"good")

    def test_crash_loop_triggers_automatic_rollback_to_prev(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bin_dir = root / "bin"
            svc_dir = root / "service"
            store = root / "store"
            log_dir = root / "log"
            bin_dir.mkdir()
            (svc_dir / "crowbar-shell").mkdir(parents=True)
            (log_dir / "crowbar-shell").mkdir(parents=True)
            (log_dir / "crowbar-shell/current").write_text("panic: boom\n", encoding="utf-8")

            (bin_dir / "crowbaros-shell").write_bytes(b"good-v1")
            bad = root / "bad-v2"
            bad.write_bytes(b"crash-v2")
            crowbar_dev.atomic_install_binary(bad, "crowbaros-shell", bin_dir=bin_dir, store=store, check_ldd=False)

            calls = []
            statuses = iter(
                [
                    "run: /var/service/crowbar-shell: (pid 100) 50s\n",
                    "run: /var/service/crowbar-shell: (pid 200) 1s\n",
                    "run: /var/service/crowbar-shell: (pid 201) 0s\n",
                ]
            )

            def fake_sv(args):
                calls.append(args)
                if args[0] == "status":
                    return subprocess.CompletedProcess(args, 0, stdout=next(statuses), stderr="")
                return subprocess.CompletedProcess(args, 0, stdout="", stderr="")

            ok = crowbar_dev.restart_and_verify_service(
                "crowbar-shell",
                service_dir=svc_dir,
                bin_dir=bin_dir,
                store=store,
                log_dir=log_dir,
                stability_seconds=1.5,
                poll_interval=0.5,
                sv_runner=fake_sv,
                sleep_fn=lambda _: None,
            )
            self.assertFalse(ok)
            self.assertEqual((bin_dir / "crowbaros-shell").read_bytes(), b"good-v1")
            restart_calls = [c for c in calls if c[0] == "restart"]
            self.assertEqual(len(restart_calls), 2)
            self.assertIn("auto-rollback crowbar-shell", (store / "log").read_text(encoding="utf-8"))

    def test_crash_loop_rollback_restores_only_binaries_installed_by_this_apply(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bin_dir = root / "bin"
            svc_dir = root / "service"
            store = root / "store"
            bin_dir.mkdir()
            (svc_dir / "crowbar-shell").mkdir(parents=True)

            (bin_dir / "crowbar-launcher").write_bytes(b"launcher-orig")
            new_launcher = root / "launcher-v2"
            new_launcher.write_bytes(b"launcher-v2")
            crowbar_dev.atomic_install_binary(
                new_launcher, "crowbar-launcher", bin_dir=bin_dir, store=store, check_ldd=False
            )

            (bin_dir / "crowbaros-shell").write_bytes(b"shell-v1")
            bad_shell = root / "shell-crash"
            bad_shell.write_bytes(b"shell-crash")
            crowbar_dev.atomic_install_binary(
                bad_shell, "crowbaros-shell", bin_dir=bin_dir, store=store, check_ldd=False
            )

            statuses = iter(
                [
                    "run: /var/service/crowbar-shell: (pid 100) 50s\n",
                    "down: /var/service/crowbar-shell: 1s, normally up\n",
                ]
            )

            def fake_sv(args):
                if args[0] == "status":
                    return subprocess.CompletedProcess(args, 0, stdout=next(statuses), stderr="")
                return subprocess.CompletedProcess(args, 0, stdout="", stderr="")

            ok = crowbar_dev.restart_and_verify_service(
                "crowbar-shell",
                service_dir=svc_dir,
                bin_dir=bin_dir,
                store=store,
                installed_binaries=("crowbaros-shell",),
                stability_seconds=1.0,
                poll_interval=0.5,
                sv_runner=fake_sv,
                sleep_fn=lambda _: None,
            )
            self.assertFalse(ok)
            self.assertEqual((bin_dir / "crowbaros-shell").read_bytes(), b"shell-v1")
            self.assertEqual((bin_dir / "crowbar-launcher").read_bytes(), b"launcher-v2")

    def test_healthy_service_restart_keeps_new_binary(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            bin_dir = root / "bin"
            svc_dir = root / "service"
            store = root / "store"
            bin_dir.mkdir()
            (svc_dir / "crowbar-shell").mkdir(parents=True)
            (bin_dir / "crowbaros-shell").write_bytes(b"good-v1")
            new_bin = root / "good-v2"
            new_bin.write_bytes(b"good-v2")
            crowbar_dev.atomic_install_binary(new_bin, "crowbaros-shell", bin_dir=bin_dir, store=store, check_ldd=False)

            statuses = iter(
                [
                    "run: /var/service/crowbar-shell: (pid 100) 50s\n",
                    "run: /var/service/crowbar-shell: (pid 200) 1s\n",
                    "run: /var/service/crowbar-shell: (pid 200) 2s\n",
                    "run: /var/service/crowbar-shell: (pid 200) 3s\n",
                ]
            )

            def fake_sv(args):
                if args[0] == "status":
                    return subprocess.CompletedProcess(args, 0, stdout=next(statuses), stderr="")
                return subprocess.CompletedProcess(args, 0, stdout="", stderr="")

            ok = crowbar_dev.restart_and_verify_service(
                "crowbar-shell",
                service_dir=svc_dir,
                bin_dir=bin_dir,
                store=store,
                stability_seconds=1.0,
                poll_interval=0.5,
                sv_runner=fake_sv,
                sleep_fn=lambda _: None,
            )
            self.assertTrue(ok)
            self.assertEqual((bin_dir / "crowbaros-shell").read_bytes(), b"good-v2")


class LeverWatchdog(unittest.TestCase):
    def test_watchdog_waits_for_thread_turn_to_finish_before_restarting(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            svc_dir = root / "service"
            bin_dir = root / "bin"
            store = root / "store"
            (svc_dir / "crowbar-lever").mkdir(parents=True)
            bin_dir.mkdir()

            status_replies = iter(
                [
                    "Lever 0.1.0: OpenCode (running).\nWorking: t-abc123.\n",
                    "Lever 0.1.0: OpenCode (running).\nWorking: t-abc123.\n",
                    "Lever 0.1.0: OpenCode (idle).\n",
                ]
            )
            polls = []

            def fake_status():
                text = next(status_replies)
                polls.append(text)
                return subprocess.CompletedProcess(["crowbar-agent"], 0, stdout=text, stderr="")

            sv_calls = []
            sv_states = iter(
                [
                    "run: /var/service/crowbar-lever: (pid 10) 100s\n",
                    *[f"run: /var/service/crowbar-lever: (pid 20) {i}s\n" for i in range(1, 15)],
                ]
            )

            def fake_sv(args):
                sv_calls.append(args)
                if args[0] == "status":
                    return subprocess.CompletedProcess(args, 0, stdout=next(sv_states), stderr="")
                return subprocess.CompletedProcess(args, 0, stdout="", stderr="")

            rc = crowbar_dev.run_lever_watchdog(
                "t-abc123",
                timeout=30.0,
                store=store,
                service_dir=svc_dir,
                bin_dir=bin_dir,
                poll_interval=0.1,
                settle_seconds=0.1,
                status_runner=fake_status,
                sv_runner=fake_sv,
                sleep_fn=lambda _: None,
            )
            self.assertEqual(rc, 0)
            self.assertEqual(len(polls), 3)
            self.assertTrue(any(c[0] == "restart" for c in sv_calls))
            self.assertIn("idle=True", (store / "log").read_text(encoding="utf-8"))


class SetupHelpers(unittest.TestCase):
    def test_native_setup_includes_gallery_tools_with_or_without_a_vm(self):
        for flags in ([], ["--no-vm"]):
            with self.subTest(flags=flags), contextlib.redirect_stdout(io.StringIO()) as output:
                crowbar_dev.main(["setup", *flags, "--dry-run"])
                packages = output.getvalue().splitlines()[0].split()
                for package in ("sway", "wtype", "grim"):
                    self.assertEqual(packages.count(package), 1)
                self.assertNotIn("swaymsg", packages)
                self.assertEqual("qemu-img" in packages, not flags)

    def test_gallery_setup_installs_only_the_host_packages(self):
        def install(argv, *, cwd, snapshot_label):
            self.assertEqual(argv[-2], "_setup-root")
            self.assertTrue(snapshot_label)
            with patch.object(Path, "is_file", return_value=True):
                crowbar_dev.run_setup_root(argv[-1])

        with (patch.object(crowbar_dev, "elevate_command", side_effect=install),
              patch.object(crowbar_dev, "install_packages") as packages,
              patch.object(crowbar_dev.subprocess, "run") as run,
              patch.object(image, "rust_toolchain") as rust):
            crowbar_dev.main(["setup", "gallery"])
            packages.assert_called_once_with(["sway", "wtype", "grim"])
            run.assert_not_called()
            rust.assert_not_called()

    def test_ensure_subid_entry_is_idempotent_and_avoids_overlap(self):
        initial = "alice:100000:65536\n"
        unchanged, changed = crowbar_dev.ensure_subid_entry(initial, "alice")
        self.assertFalse(changed)
        self.assertEqual(unchanged, initial)

        updated, changed = crowbar_dev.ensure_subid_entry(initial, "bob")
        self.assertTrue(changed)
        self.assertEqual(updated, "alice:100000:65536\nbob:165536:65536\n")

    def test_find_ovmf_firmware_discovers_available_pair(self):
        with tempfile.TemporaryDirectory() as tmp:
            code = Path(tmp) / "OVMF_CODE.fd"
            vars_f = Path(tmp) / "OVMF_VARS.fd"
            code.write_bytes(b"code")
            vars_f.write_bytes(b"vars")
            found = crowbar_dev.find_ovmf_firmware([str(code)], [str(vars_f)])
            self.assertEqual(found, (code, vars_f))

    def test_nested_command_args_populates_required_sockets_and_uids(self):
        argv = crowbar_dev.nested_command_args("/bin/fulcrum", "/run/nested", 1003)
        self.assertEqual(
            argv,
            [
                "/bin/fulcrum",
                "--backend",
                "nested",
                "--shell-socket",
                "/run/nested/shell.sock",
                "--shell-uid",
                "1003",
                "--apps-socket",
                "/run/nested/apps.sock",
                "--apps-uid",
                "1003",
            ],
        )
        custom = crowbar_dev.nested_command_args(
            "/bin/fulcrum", "/run/nested", 1003, ["--", "--shell-uid", "2000"]
        )
        self.assertIn("--apps-uid", custom)
        self.assertEqual(custom.count("--shell-uid"), 1)
        self.assertEqual(custom[custom.index("--shell-uid") + 1], "2000")

    def test_link_rust_toolchain_links_available_tools_and_preserves_regular_files(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            home = root / "home"
            tc1 = root / "tc1"
            tc2 = root / "tc2"
            for tc in (tc1, tc2):
                (tc / "bin").mkdir(parents=True)
                for tool in ("cargo", "rustc", "rustfmt", "cargo-clippy"):
                    (tc / "bin" / tool).write_bytes(b"bin")
            (home / ".local/bin").mkdir(parents=True)
            (home / ".local/bin/cargo").write_bytes(b"custom-cargo")

            link, linked, skipped = crowbar_dev.link_rust_toolchain(tc1, home=home)
            self.assertEqual(link.resolve(), tc1.resolve())
            self.assertEqual(skipped, ["cargo"])
            self.assertEqual(linked, ["rustc", "rustfmt", "cargo-clippy"])
            self.assertEqual((home / ".local/bin/cargo").read_bytes(), b"custom-cargo")
            self.assertEqual((home / ".local/bin/rustc").resolve(), (tc1 / "bin/rustc").resolve())

            link2, linked2, skipped2 = crowbar_dev.link_rust_toolchain(tc2, home=home)
            self.assertEqual(link2.resolve(), tc2.resolve())
            self.assertEqual(skipped2, ["cargo"])
            self.assertEqual(linked2, ["rustc", "rustfmt", "cargo-clippy"])
            self.assertEqual((home / ".local/bin/rustc").resolve(), (tc2 / "bin/rustc").resolve())

    def test_ensure_rust_dev_components_installs_only_when_missing(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            tc = root / "rust-toolchain"
            (tc / "bin").mkdir(parents=True)
            name = crowbar_dev.CFG["rust_url"].rsplit("/", 1)[1].removesuffix(".tar.xz")
            archive = root / "rust.tar.xz"
            src = root / "src" / name
            src.mkdir(parents=True)
            (src / "install.sh").write_text("#!/bin/sh\n", encoding="utf-8")
            with tarfile.open(archive, "w:xz") as tar:
                tar.add(src, arcname=name)

            calls = []

            def fake_run(*args, **kwargs):
                calls.append(args)
                for tool in ("cargo-clippy", "clippy-driver", "rustfmt", "cargo-fmt"):
                    (tc / "bin" / tool).write_bytes(b"installed")
                    (tc / "bin" / tool).chmod(0o755)

            installed = crowbar_dev.ensure_rust_dev_components(
                tc, archive_fn=lambda: archive, runner=fake_run
            )
            self.assertTrue(installed)
            self.assertEqual(len(calls), 1)
            self.assertIn(f"--prefix={tc}", calls[0])
            self.assertIn("--components=clippy-preview,rustfmt-preview", calls[0])

            second = crowbar_dev.ensure_rust_dev_components(
                tc, archive_fn=lambda: archive, runner=fake_run
            )
            self.assertFalse(second)
            self.assertEqual(len(calls), 1)

            for tool in crowbar_dev.RUST_DEV_TOOLS:
                binary = tc / "bin" / tool
                binary.chmod(0o644)
                self.assertTrue(crowbar_dev.ensure_rust_dev_components(
                    tc, archive_fn=lambda: archive, runner=fake_run
                ))
                self.assertTrue(os.access(binary, os.X_OK))
                binary.unlink()
                self.assertTrue(crowbar_dev.ensure_rust_dev_components(
                    tc, archive_fn=lambda: archive, runner=fake_run
                ))
                self.assertTrue((tc / "bin" / tool).is_file())


if __name__ == "__main__":
    unittest.main()
