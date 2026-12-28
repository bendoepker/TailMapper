from pydantic import BaseModel
import commentjson as json
import jwt
import logging
from datetime import timedelta
from fastapi import HTTPException, Depends
from fastapi.security import HTTPBearer
from typing import Annotated
from os import getenv
from uuid import UUID
from functools import reduce

# WARN: This is for development / testing only, production values should
#       be supplied to system environment variables via the container
from dotenv import load_dotenv
load_dotenv()
del load_dotenv
# WARN: END WARNING

logger = logging.getLogger(__name__)

class SingletonMeta(type(BaseModel)):
    """Constructs the class once, then returns that same instance on every call"""
    _instances = {}

    def __call__(cls, *args, **kwargs):
        if cls not in SingletonMeta._instances:
            SingletonMeta._instances[cls] = super().__call__(*args, **kwargs)
        return SingletonMeta._instances[cls]

class Config(BaseModel, metaclass=SingletonMeta):
    class DBConnectionConfig(BaseModel):
        class ConnectionPoolConfig(BaseModel):
            min_size: int
            max_size: int
        server: str
        port: int
        database: str
        username: str
        password: str
        connection_pool: ConnectionPoolConfig
    db_connection: DBConnectionConfig
    secret_key: str
    keep_alive_timeout: timedelta

    def __init__(self):
        super().__init__(**load_config())

def deep_merge(base: dict, override: dict) -> dict:
    merged = base.copy()
    for k, v in override.items():
        if isinstance(v, dict) and isinstance(merged.get(k), dict):
            merged[k] = deep_merge(merged[k], v)
        else:
            merged[k] = v
    return merged

def load_default_config() -> dict:
    with open('default.config.json', 'r', encoding='utf-8') as f:
        # data = json.load(f)
        return json.load(f)

def load_user_config() -> dict:
    config_path = getenv('APP_CONFIG')
    if config_path is None:
        return {}
    try:
        with open(config_path, 'r', encoding='utf-8') as f:
            return json.load(f)
    except Exception:
        return {}

def load_environment_config() -> dict:
    env_conf = dict()

    # Config variables under db_connection in the json config
    db_env_vars = {
            "DB_USERNAME": "username",
            "DB_PASSWORD": "password",
            "DB_DATABASE": "database",
            "DB_SERVER":   "server",
            "DB_PORT":     "port",
            }
    db_conf = dict()
    for k, v in db_env_vars.items():
        if getenv(k) is not None:
            db_conf[v] = getenv(k)

    if len(db_conf) > 0:
        env_conf["db_connection"] = db_conf

    # Top level variables in the json config
    env_vars = {
            "SECRET_KEY": "secret_key",
            }
    for k, v in env_vars.items():
        if getenv(k) is not None:
            env_conf[v] = getenv(k)

    return env_conf

def load_config() -> dict:
    """
    Load the default config and override values with user supplied values

    Precedence (Highest to Lowest):
        Environment Variables
        User Supplied Config
        Default Config
    """
    default = load_default_config()
    user = load_user_config()
    env = load_environment_config()

    # construct a dict by overriding values from lowest precedence to highest precedence
    return reduce(deep_merge, [default, user, env])

async def validate_user(token: Annotated[str, Depends(HTTPBearer())]):
    key = Config().secret_key
    try:
        if jwt.decode(token.credentials, key, algorithms=["HS256"]):
            return
    except (jwt.ExpiredSignatureError, jwt.InvalidTokenError) as e:
        logger.error(e)
        return HTTPException(401)

async def get_user_id(token: Annotated[str, Depends(HTTPBearer())]):
    key = Config().secret_key
    try:
        json = jwt.decode(token.credentials, key, algorithms=["HS256"])
        return UUID(json['sub'])
    except (jwt.ExpiredSignatureError, jwt.InvalidTokenError) as e:
        logger.error(e)
        raise HTTPException(500)

UserIdDep = Annotated[UUID, Depends(get_user_id)]
