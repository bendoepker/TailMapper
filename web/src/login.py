from fastapi import Depends
from fastapi.security import OAuth2PasswordBearer, OAuth2PasswordRequestForm
from typing import Annotated
from server import auth_router
from util import Config

oauth2_scheme = OAuth2PasswordBearer(tokenUrl="token")

@auth_router.post("/token")
async def post_token(form_data: Annotated[OAuth2PasswordRequestForm, Depends()]):
    key = Config().secret_key
