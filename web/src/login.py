from fastapi import Depends, HTTPException, APIRouter, Form
from typing import Annotated
from pydantic import BaseModel
from datetime import datetime, timedelta, timezone
from pwdlib import PasswordHash
import jwt
from .postgres import pg
from asyncpg.exceptions import PostgresError
from .util import Config
import logging

logger = logging.getLogger(__name__)

password_hash = PasswordHash.recommended()

router = APIRouter()

class RegisterUserParams(BaseModel):
    name: str
    email: str
    password: str

@router.post("/token")
async def post_token(email: Annotated[str, Form()], password: Annotated[str, Form()]):
    key = Config().secret_key
    try:
        row = await pg.fetchone("SELECT * FROM users WHERE email = $1", email)
        if row is None:
            raise HTTPException(401)
        hash = row['password_hash']
    except PostgresError:
        raise HTTPException(500)
    if password_hash.verify(password, hash):
        payload = {
            "sub": str(row['id']),
            "exp": datetime.now(timezone.utc) + timedelta(hours=24),
            "iat": datetime.now(timezone.utc),
        }
        token = jwt.encode(payload, key, algorithm="HS256")
        return token
    else:
        raise HTTPException(401)

@router.post("/register")
async def register_user(reg_params: RegisterUserParams):
    try:
        key = Config().secret_key
        id = await create_user(reg_params.name, reg_params.email, reg_params.password)

        return jwt.encode({
            "sub": str(id),
            "exp": datetime.now(timezone.utc) + timedelta(hours=24),
            "iat": datetime.now(timezone.utc),
        }, key, algorithm="HS256")

    except PostgresError:
        raise HTTPException(500)

async def create_user(name: str, email: str, password: str):
    try:
        row = await pg.fetchone("SELECT * FROM users WHERE email = $1", email)
        if row is not None:
            raise HTTPException(401)
        p_hash = password_hash.hash(password)

        user = await pg.insert("users", {
            "name": name,
            "email": email,
            "password_hash": p_hash
        }, "id")
        assert user is not None

        return str(user['id'])
    except PostgresError as e:
        logger.error(e)
        raise
