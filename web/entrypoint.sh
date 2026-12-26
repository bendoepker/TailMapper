#! /bin/bash

set -euo pipefail

# Run migrations
python -m migrations.run_migrations.py

# Start the server
fastapi run
