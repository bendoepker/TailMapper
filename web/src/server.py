from fastapi import FastAPI, APIRouter, Depends
from contextlib import asynccontextmanager
from .postgres import pg
from .util import Config, validate_user
from .login import router as login_router
from .connection import router as connection_router, auto_disconnect
from .sites import router as sites_router
import asyncio

auth_router = APIRouter(
        prefix="/v1",
        )
auth_router.include_router(login_router)

v1_router = APIRouter(
        dependencies=[Depends(validate_user)],
        prefix="/v1/api",
        )
v1_router.include_router(connection_router)
v1_router.include_router(sites_router)

@v1_router.get("/health")
async def get_root():
    return {"status": "ok"}

@asynccontextmanager
async def lifespan(app: FastAPI):
    db_conf = Config().db_connection
    disconnect_task = asyncio.create_task(auto_disconnect())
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

    disconnect_task.cancel()
    await pg.disconnect()

app = FastAPI(
        title="TailMapper API",
        lifespan=lifespan,
        )

app.include_router(v1_router)
app.include_router(auth_router)
