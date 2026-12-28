from fastapi import APIRouter, HTTPException
from .postgres import pg
from .util import UserIdDep
from asyncpg.exceptions import PostgresError
from pydantic import BaseModel
from datetime import datetime
import logging

logger = logging.getLogger(__name__)
router = APIRouter()

@router.get("/sites")
async def get_sites():
    try:
        sites = await pg.fetch("""
            SELECT
                s.id,
                s.name,
                s.created_at,
                cu.name AS created_by,
                s.modified_at,
                mu.name AS modified_by
            FROM sites s
            LEFT JOIN users cu ON s.created_by_id = cu.id
            LEFT JOIN users mu ON s.modified_by_id = mu.id
        """)
        return [{
            "id": s['id'],
            "name": s['name'],
            "created_at": s['created_at'],
            "created_by": s['created_by'],
            "modified_at": s['modified_at'],
            "modified_by": s['modified_by']
        } for s in sites]
    except PostgresError as e:
        logger.error(e)
        raise HTTPException(500)

class CreateSiteParams(BaseModel):
    id: int
    name: str

@router.post("/sites")
async def post_sites(sites: CreateSiteParams, user_id: UserIdDep):
    try:
        exists = await pg.fetchone("SELECT * FROM sites WHERE id = $1 OR name = $2", sites.id, sites.name)
        if exists is not None:
            raise HTTPException(409, detail="Site name and id must be unique")
        await pg.insert("sites", {
            "id": sites.id,
            "name": sites.name,
            "created_at": datetime.now(),
            "created_by_id": user_id,
            "modified_at": datetime.now(),
            "modified_by_id": user_id,
        })
    except PostgresError as e:
        logger.error(e)
        raise HTTPException(500)

class EditSiteParams(BaseModel):
    name: str

@router.patch("/sites/{site_id}")
async def patch_sites(site_id: int, params: EditSiteParams, user_id: UserIdDep):
    try:
        exists = await pg.fetchone("SELECT * FROM sites WHERE id = $1", site_id)
        if exists is None:
            return HTTPException(404)
        await pg.update("sites", {
            "name": params.name,
            "modified_at": datetime.now(),
            "modified_by_id": user_id
            },
            "id = $1",
            (site_id,)
        )
    except PostgresError as e:
        logger.error(e)
        raise HTTPException(500)
