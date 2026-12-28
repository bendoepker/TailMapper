from .login import create_user
from .postgres import pg
from .util import Config
from getpass import getpass
from asyncio import new_event_loop, AbstractEventLoop
import argparse as ap

loop: AbstractEventLoop
parser = ap.ArgumentParser()

subparsers = parser.add_subparsers(
        dest="create-user",
        required=True,
        help="Create a user"
        )

def handle_create_user(args):
    global loop
    if args.password == "stdin":
        password = getpass("Enter your password")
    else:
        password = args.password
    loop.run_until_complete(create_user(args.name, args.email, password))

create_user_parser = subparsers.add_parser("create-user", help="Create a new user")
create_user_parser.add_argument("--name", required=True, action="store")
create_user_parser.add_argument("--email", required=True, action="store")
create_user_parser.add_argument("--password",
                                action="store",
                                default="stdin")
create_user_parser.set_defaults(func=handle_create_user)

def main():
    global loop
    loop = new_event_loop()

    db_conf = Config().db_connection
    loop.run_until_complete(pg.connect(
            server=db_conf.server,
            port=db_conf.port,
            database=db_conf.database,
            username=db_conf.username,
            password=db_conf.password,
            max_size=db_conf.connection_pool.max_size,
            min_size=db_conf.connection_pool.min_size
            ))

    args = parser.parse_args()
    args.func(args)

    loop.run_until_complete(pg.disconnect())

    loop.close()
