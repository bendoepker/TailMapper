import os
import sys
from pathlib import Path
from src.util import Config
from urllib.parse import quote
from subprocess import run as run_subprocess
from shutil import which

config = Config()

# Set the liquibase environment variables
os.environ["LIQUIBASE_COMMAND_USERNAME"] = config.db_connection.username
os.environ["LIQUIBASE_COMMAND_PASSWORD"] = config.db_connection.password
os.environ["LIQUIBASE_COMMAND_URL"] = (
        "jdbc:postgresql://" +
        f"{quote(config.db_connection.server)}" +
        f":{quote(str(config.db_connection.port))}" +
        f"/{quote(config.db_connection.database)}"
)

MIGRATIONS_DIR = Path(__file__).resolve().parent

executable = which("liquibase")
assert executable is not None

# Run the migrations
result = run_subprocess(
    [
        executable,
        # f"--defaults-file={str(CURRENT_FILE)}/migrations/liquibase.properties",
        # Liquibase resolves the changelog relative to the search path, absolute paths are not found
        f"--search-path={MIGRATIONS_DIR}",
        "--changelog-file=changelog.yml",
        f"--show-banner=false",
        f"--driver=org.postgresql.Driver",
        "update",
    ],
    cwd=".",
    env=os.environ,
)

sys.exit(result.returncode)
