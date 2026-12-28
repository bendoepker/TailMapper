from fastapi import APIRouter, HTTPException
from pydantic import BaseModel
from .postgres import pg
from .util import UserIdDep, Config
from asyncpg.exceptions import PostgresError
from datetime import datetime
import asyncio
import logging

logger = logging.getLogger(__name__)
router = APIRouter()

@router.post("/connect/{site_id}")
async def post_connect(site_id: int, user_id: UserIdDep):
    try:
        connected = await pg.fetch("""
            SELECT *
            FROM user_connections
            WHERE site_id = $1 AND user_id = $2
        """, site_id, user_id)
        if connected:
            raise HTTPException(409)

        site_exists = await pg.fetchone("""
            SELECT * FROM sites WHERE id = $1
        """, site_id)
        if site_exists is None:
            raise HTTPException(422)

        await pg.insert("user_connections",
                        {
                            "user_id": user_id,
                            "site_id": site_id,
                            "established_at": datetime.now(),
                            "last_seen_at": datetime.now()
                        })
    except PostgresError as e:
        logger.error(e)
        raise HTTPException(500)

@router.post("/disconnect/{site_id}")
async def post_disconnect_site(site_id: int, user_id: UserIdDep):
    try:
        connected = await pg.fetch("""
            SELECT *
            FROM user_connections
            WHERE site_id = $1 AND user_id = $2
        """, site_id, user_id)
        if connected is None:
            raise HTTPException(404)

        await pg.update("user_connections",
                        {"disconnected_at": datetime.now()},
                        "site_id = $1 AND user_id = $2",
                        (site_id, user_id))
    except PostgresError as e:
        logger.error(e)
        raise HTTPException(500)

@router.get("/connections")
async def get_connections():
    try:
        rows = await pg.fetch("""
            SELECT
                u.name as user,
                s.name as site,
                uc.established_at,
                uc.last_seen_at
            FROM user_connections uc
            LEFT JOIN users u ON u.id = uc.user_id
            LEFT JOIN sites s ON s.id = uc.site_id
            WHERE uc.disconnected_at IS NULL
        """)
        return [{
            "user": row['user'],
            "site": row['site'],
            "established_at": row['established_at'],
            "last_seen_at": row['last_seen_at']
        } for row in rows]
    except PostgresError as e:
        logger.error(e)
        raise HTTPException(500)

class KeepAliveParams(BaseModel):
    site_ids: list[int]

@router.post("/keep-alive")
async def post_keep_alive(user_id: UserIdDep, sites: KeepAliveParams):
    try:
        active_connections = await pg.fetch("""
            SELECT * FROM user_connections uc
            WHERE user_id = $1 AND disconnected_at IS NULL
        """, user_id)

        kill_connections = [(datetime.now(), user_id, c['site_id']) for c in active_connections if c['site_id'] not in sites.site_ids]
        update_connections = [(datetime.now(), user_id, c['site_id']) for c in active_connections if c['site_id'] in sites.site_ids]

        await pg.update_many_raw("""
            UPDATE user_connections uc
            SET uc.disconnected_at = $1
            WHERE uc.user_id = $2 AND uc.site_id = $3
        """, kill_connections)

        await pg.update_many_raw("""
            UPDATE user_connections uc
            SET uc.last_seen_at = $1
            WHERE uc.user_id = $2 AND uc.site_id = $3
        """, update_connections)

    except PostgresError as e:
        logger.error(e)
        raise HTTPException(500)

@router.get("/keep-alive-rate")
async def get_keep_alive_rate():
    seconds = Config().keep_alive_timeout.total_seconds()
    hours = 0
    minutes = 0
    if seconds > 3600:
        hours = int(seconds / 3600)
        seconds = seconds % 3600
    if seconds > 60:
        minutes = int(seconds / 60)
    seconds = int(seconds % 60)
    return {
            "time": f"{hours:02}:{minutes:02}:{seconds:02}"
    }

async def auto_disconnect():
    timeout = Config().keep_alive_timeout
    while True:
        try:
            cur_time = datetime.now()
            connections = await pg.fetch("""
                SELECT site_id, user_id
                FROM user_connections
                WHERE disconnected_at IS NULL
                    AND last_seen_at < $1
            """, cur_time - timeout)
            conns = [(cur_time, c['site_id'], c['user_id']) for c in connections]

            if len(conns) > 0:
                await pg.update_many_raw("""
                    UPDATE user_connections
                    SET disconnected_at = $1
                    WHERE site_id = $2 AND user_id = $3 AND disconnected_at IS NULL
                """, conns)

        except asyncio.CancelledError:
            break

        await asyncio.sleep(5)
