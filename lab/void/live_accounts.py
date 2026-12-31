"""Finds how each real harness signs in for a live session.

A gateway key in the person's own CLI settings is handed to one session in memory. Any other login is made
for the lab, in a folder of its own, so no session copies or refreshes the person's login.
"""
from dataclasses import dataclass, field
import fcntl
import json
import os
from pathlib import Path
import shutil
import tomllib

CLAUDE_CONNECTION = ('ANTHROPIC_BASE_URL', 'ANTHROPIC_AUTH_TOKEN', 'ANTHROPIC_API_KEY', 'CLAUDE_CODE_OAUTH_TOKEN')


class NotSignedIn(Exception):
    pass


@dataclass(frozen=True)
class Harness:
    kind: str
    instance: str
    label: str
    program: str
    model: str
    effort: str | None
    folder: str | None = None
    login: tuple = ()
    saved: str | None = None
    settings: dict = field(default_factory=dict)


HARNESSES = {
    'claude': Harness('claude-code', 'claude-code', 'Claude Code', 'claude', 'haiku', None,
                      '.claude', ('auth', 'login'), '.credentials.json'),
    'codex': Harness('codex', 'builtin-codex', 'Codex', 'codex', 'gpt-6.1-terra', 'medium',
                     '.codex', ('login', '--device-auth'), 'auth.json'),
    'opencode': Harness('opencode', 'opencode', 'OpenCode', 'opencode', 'opencode/big-pickle', None,
                        settings={'free_hosted_models': True}),
    'antigravity': Harness('antigravity', 'builtin-antigravity', 'Antigravity', 'agy', 'gemini-helium-low', None,
                           '.gemini', ('login', '--no-browser'), 'antigravity-cli/antigravity-oauth-token'),
}


@dataclass(frozen=True)
class SignIn:
    how: str
    folder: Path | None = None
    files: dict = field(default_factory=dict, repr=False)


def lab_folder(name, environ=os.environ):
    state = environ.get('XDG_STATE_HOME') or Path(environ['HOME']) / '.local/state'
    return Path(state) / 'crowbaros-lab/accounts' / name


def find_program(name, environ=os.environ):
    """The program on PATH that a session can run: one outside the person's home, which it cannot see."""
    home = Path(environ['HOME']).resolve()
    for folder in environ['PATH'].split(os.pathsep):
        found = shutil.which(name, path=folder) if folder else None
        if found and not Path(found).resolve().is_relative_to(home):
            return found
    raise NotSignedIn(f'{name} is not installed outside your home folder, where a session can run it')


def toml_value(value):
    if isinstance(value, dict):
        return '{' + ', '.join(f'{json.dumps(key)} = {toml_value(entry)}' for key, entry in value.items()) + '}'
    if isinstance(value, list):
        return '[' + ', '.join(map(toml_value, value)) + ']'
    if isinstance(value, (str, bool, int, float)):
        return json.dumps(value, ensure_ascii=False).replace('\x7f', '\\u007f')
    raise ValueError(f'Cannot carry a {type(value).__name__} from Codex settings')


def claude_gateway(home):
    try:
        env = json.loads((home / '.claude/settings.json').read_text()).get('env') or {}
    except FileNotFoundError:
        return {}
    connection = {name: env[name] for name in CLAUDE_CONNECTION if env.get(name)}
    if not connection.keys() - {'ANTHROPIC_BASE_URL'}:
        return {}
    return {'.claude/settings.json': json.dumps({'env': connection}).encode()}


def codex_gateway(home):
    try:
        settings = tomllib.loads((home / '.codex/config.toml').read_text())
    except FileNotFoundError:
        return {}
    name = settings.get('model_provider')
    provider = settings.get('model_providers', {}).get(name)
    if not provider or not provider.get('experimental_bearer_token'):
        return {}
    text = f'model_provider = {toml_value(name)}\n[model_providers]\n{toml_value(name)} = {toml_value(provider)}\n'
    return {'.codex/config.toml': text.encode()}


GATEWAYS = {'claude': claude_gateway, 'codex': codex_gateway}


def sign_in(name, environ=os.environ):
    """How the harness signs in: the lab's own login, then a gateway key, then a free Model."""
    harness = HARNESSES[name]
    if harness.folder is None:
        return SignIn('free hosted Models, no account')
    folder = lab_folder(name, environ)
    if (folder / harness.saved).is_file():
        return SignIn("the lab's own login", folder=folder)
    try:
        files = GATEWAYS[name](Path(environ['HOME'])) if name in GATEWAYS else {}
    except (ValueError, AttributeError, TypeError, OSError) as error:
        raise NotSignedIn(f"{harness.label}'s own settings cannot be read for a gateway: {type(error).__name__}") from None
    if files:
        return SignIn('the gateway key in your own CLI settings', files=files)
    raise NotSignedIn(f'{harness.label} has no login a session can use. Ask the person to run: '
                      f'lab/void/live_session.py sign-in {name}')


def lock(path, busy):
    """Holds `path` until the descriptor this returns is closed everywhere, or raises NotSignedIn with `busy`."""
    path.parent.mkdir(parents=True, exist_ok=True, mode=0o700)
    descriptor = os.open(path, os.O_RDWR | os.O_CREAT | os.O_CLOEXEC, 0o600)
    try:
        fcntl.flock(descriptor, fcntl.LOCK_EX | fcntl.LOCK_NB)
    except BlockingIOError:
        os.close(descriptor)
        raise NotSignedIn(busy) from None
    return descriptor


def lock_login(name, environ=os.environ):
    """One session at a time may use a login that refreshes."""
    folder = lab_folder(name, environ)
    return lock(folder.with_name(f'{name}.lock'),
                f"Another session is using the lab's {HARNESSES[name].label} login. Stop it first")


def keep_only_login(name, folder, into):
    """Moves everything but the login out of the lab's folder, so nothing a Model wrote loads in a later session."""
    saved = Path(HARNESSES[name].saved)
    for level in [*reversed(saved.parents), saved][1:]:
        parent = folder / level.parent
        if parent.is_symlink() or not parent.is_dir():
            continue
        parent.chmod(0o700)
        for entry in list(parent.iterdir()):
            if entry.name != level.name:
                if entry.is_dir() and not entry.is_symlink():
                    entry.chmod(0o700)
                    for inside, folders, _ in os.walk(entry):
                        for child in (Path(inside) / child for child in folders):
                            if not child.is_symlink():
                                child.chmod(0o700)
                target = into / level.parent
                target.mkdir(parents=True, exist_ok=True, mode=0o700)
                shutil.move(entry, target / entry.name)
