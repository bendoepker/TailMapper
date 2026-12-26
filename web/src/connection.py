from server import v1_router

@v1_router.post("/connect/{site}")
async def post_connect(site: int):
    pass

@v1_router.post("/disconnect/{site}")
async def post_disconnect_site(site: int):
    pass

@v1_router.get("/connections")
async def get_connections():
    pass
