from fastapi import FastAPI, APIRouter, Depends
from postgres import PG
from util import Config
from contextlib import asynccontextmanager

auth_router = APIRouter(
        prefix="/v1"
        )

async def verify_token():
    pass

v1_router = APIRouter(
        dependencies=[Depends(verify_token)]
        )

@v1_router.get("/")
async def get_root():
    return {"status": "ok"}

pg = PG()

@asynccontextmanager
async def lifespan(app: FastAPI):
    db_conf = Config().db_connection
    await pg.connect(
            server=db_conf.server,
            port=db_conf.port,
            database=db_conf.database,
            username=db_conf.username,
            password=db_conf.password,
            max_size=db_conf.connection_pool.max_size,
            min_size=db_conf.connection_pool.min_size
            )
    yield

    await pg.disconnect()

app = FastAPI(
        title="TailMapper API",
        lifespan=lifespan,
        )

app.include_router(v1_router)
app.include_router(auth_router)
