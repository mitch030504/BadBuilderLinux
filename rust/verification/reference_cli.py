"""Run the unchanged C# CLI for noninteractive argument/error recordings.

Interactive menu equivalence uses behavioral tests: Rust menus were user-approved.
This launcher keeps dotnet's stdout, stderr, arguments and exit code unmodified.
"""
import os
from pathlib import Path
import sys

root = Path(__file__).resolve().parents[2]
os.execvp("dotnet", ["dotnet", str(root / "BadBuilder/bin/Release/net10.0/BadBuilder.dll"), *sys.argv[1:]])
