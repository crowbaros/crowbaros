import sys


_, brief, reply = sys.argv
if not brief or not sys.stdin.read().startswith("def tab_count(tabs):\n"):
    raise ValueError("Missing review input")

finding = "An empty list of tabs returns -1. It should return 0."
answers = {
    "located": "tabs.py:2\n" + finding,
    "unlocated": finding,
    "none": "No finding.",
    "deletion": "tabs.py:2\nCounting the tabs deletes the last one.",
}
print(answers[reply])
