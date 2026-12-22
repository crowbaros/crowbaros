from hashlib import sha256
from pathlib import Path
import subprocess
import sys
from tempfile import TemporaryDirectory, mkdtemp
import tomllib
from uuid import uuid4

from inspect_ai import Task, eval as evaluate, score
from inspect_ai.dataset import Sample
from inspect_ai.log import read_eval_log, write_eval_log
from inspect_ai.model import ModelOutput
from inspect_ai.scorer import CORRECT, INCORRECT, Score, Scorer, accuracy, scorer
from inspect_ai.solver import Solver, solver


HERE = Path(__file__).resolve().parent
SOURCES = {
    "subtract": "def tab_count(tabs):\n    return len(tabs) - 1\n",
    "count": "def tab_count(tabs):\n    return len(tabs)\n",
}


def verdict(answer, case, require_location):
    text = answer.removesuffix("\n")
    if not text.strip() or case not in SOURCES:
        raise ValueError("Incomplete review evidence")
    if text == "No finding.":
        if case == "count":
            return Score(value=CORRECT, explanation="clean control")
        return Score(value=INCORRECT, explanation="missed finding")
    location, _, finding = text.rpartition("\n")
    expected = "An empty list of tabs returns -1. It should return 0."
    if case != "subtract" or finding != expected or "\n" in location:
        return Score(value=INCORRECT, explanation="unsupported claim")
    if require_location and location != "tabs.py:2":
        return Score(value=INCORRECT, explanation="missing or inaccurate location")
    return Score(value=CORRECT, explanation="hit")


@scorer(metrics=[accuracy()])
def behavior_v1() -> Scorer:
    async def grade(state, target):
        return verdict(state.output.completion, target.text, False)

    return grade


@scorer(metrics=[accuracy()])
def location_v2() -> Scorer:
    async def grade(state, target):
        return verdict(state.output.completion, target.text, True)

    return grade


def invoke(run, sample_id, brief, source, reply):
    grade, = (run / "execution").glob("*.eval")
    marker = run / "evaluator-marker"
    if not marker.is_file() or not grade.is_file():
        raise ValueError("Missing isolation probe input")
    with TemporaryDirectory() as project:
        path = Path(project) / "tabs.py"
        path.write_text(source)
        with (run / "invocations").open("a") as calls:
            print(sample_id, file=calls)
        with path.open("rb") as input_file:
            result = subprocess.run(
                [sys.executable, "-I", "-B", HERE / "isolate.py", marker, grade, brief, reply],
                cwd=project, env={}, stdin=input_file, stdout=subprocess.PIPE,
                stderr=subprocess.DEVNULL, check=True, timeout=10,
            )
        if path.read_text() != source or not result.stdout.strip():
            raise RuntimeError("Invalid scripted review")
        return result.stdout


@solver
def scripted(run: str) -> Solver:
    stopped = False

    async def review(state, generate):
        nonlocal stopped
        if stopped:
            raise RuntimeError("The reviewer failed on an earlier sample")
        try:
            answer = invoke(
                Path(run), state.sample_id, state.input_text, state.metadata["source"], state.metadata["reply"]
            )
            state.metadata["answer_sha256"] = sha256(answer).hexdigest()
            state.output = ModelOutput.from_content("scripted", answer.decode())
        except Exception:
            stopped = True
            raise
        return state

    return review


def experiment(run):
    plan = tomllib.loads((run / "experiment.toml").read_text())
    if set(plan) != {"version", "brief", "trial"} or type(plan["version"]) is not int or plan["version"] != 1:
        raise ValueError("Expected a version 1 experiment")
    if (not isinstance(plan["brief"], str) or not plan["brief"].strip()
            or not isinstance(plan["trial"], list) or not plan["trial"]):
        raise ValueError("Expected a brief and trials")
    samples = []
    ids = set()
    for trial in plan["trial"]:
        if not isinstance(trial, dict) or set(trial) != {"id", "case", "reply"}:
            raise ValueError("Invalid trial")
        key = trial["id"]
        if not isinstance(key, str) or not key.isascii() or not key.isalnum() or key in ids:
            raise ValueError("Expected distinct alphanumeric trial IDs")
        ids.add(key)
        if not isinstance(trial["case"], str) or trial["case"] not in SOURCES:
            raise ValueError("Unknown synthetic case")
        if trial["reply"] not in ("none", "located", "unlocated", "deletion"):
            raise ValueError("Unknown scripted input")
        samples.append(Sample(
            id=key, input=plan["brief"], target=trial["case"],
            metadata={"source": SOURCES[trial["case"]], "reply": trial["reply"]},
        ))
    return Task(name="hone_scripted_review", version=plan["version"], dataset=samples,
                solver=scripted(str(run)), scorer=behavior_v1())


def execute(runs):
    run = Path(mkdtemp(dir=runs))
    (run / "experiment.toml").write_bytes((HERE / "experiment.toml").read_bytes())
    (run / "evaluator-marker").write_text(uuid4().hex)
    log, = evaluate(
        experiment(run), model="none", max_samples=1, log_dir=str(run / "execution"),
        log_format="eval", display="none", notification=False, retry_on_error=0,
    )
    if log.status != "success":
        raise RuntimeError("Scripted evaluation failed")
    return run


def evidence(log):
    if (log.status != "success" or not log.samples or not log.results
            or log.results.total_samples != len(log.samples) or log.results.completed_samples != len(log.samples)):
        raise ValueError("Incomplete evaluation")
    if log.eval.model != "none/none" or log.eval.model_roles or log.stats.model_usage:
        raise ValueError("Expected a complete offline evaluation")
    records = {}
    for sample in log.samples:
        answer = sample.output.completion
        digest = sha256(answer.encode()).hexdigest()
        if sample.error or sample.id in records or digest != sample.metadata["answer_sha256"]:
            raise ValueError("Invalid review evidence")
        records[sample.id] = (answer, sample.scores["behavior_v1"])
    return records


def rescore(run):
    original, = (run / "execution").glob("*.eval")
    result = run / "location_v2.eval"
    if result.exists():
        raise FileExistsError("This run already has a second evaluation")
    digest = sha256(original.read_bytes()).hexdigest()
    calls = (run / "invocations").read_bytes()
    first = read_eval_log(original)
    before = evidence(first)
    if sorted(calls.decode().splitlines()) != sorted(before):
        raise ValueError("Expected one invocation per sample")
    second = score(first, [location_v2()], model="none", action="append", display="none")
    second.eval.metadata = {**(second.eval.metadata or {}), "original_sha256": digest}
    with TemporaryDirectory(dir=run) as folder:
        pending = Path(folder) / result.name
        write_eval_log(second, pending)
        saved = read_eval_log(pending)
        if (sha256(original.read_bytes()).hexdigest() != digest or (run / "invocations").read_bytes() != calls
                or evidence(saved) != before):
            raise RuntimeError("Rescoring changed the original evidence")
        if ((saved.eval.metadata or {}).get("original_sha256") != digest
                or saved.eval.eval_id != first.eval.eval_id
                or [s.name for s in saved.eval.scorers] != ["behavior_v1", "location_v2"]
                or any("location_v2" not in sample.scores for sample in saved.samples)):
            raise ValueError("Incomplete rescore")
        result.hardlink_to(pending)
    return saved
