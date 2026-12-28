import re
import asyncpg # pyright: ignore[reportMissingTypeStubs]
from contextlib import asynccontextmanager

class PGException(Exception):
    pass

class _PGExecutor:
    def __init__(self, manager: "PG"):
        self._manager = manager

    @property
    def pool(self) -> asyncpg.Pool:
        return self._manager._pool     # pyright: ignore[reportPrivateUsage]

    async def execute(self, query: str, *args) -> str:
        """
        INSERT, UPDATE, DELETE, DDL with no return vals
        """
        async with self.pool.acquire() as conn:
            return await conn.execute(query, *args)

    async def fetch(self, query: str, *args) -> list[asyncpg.Record]:
        async with self.pool.acquire() as conn:
            return await conn.fetch(query, *args)

    async def fetchone(self, query: str, *args) -> asyncpg.Record | None:
        async with self.pool.acquire() as conn:
            return await conn.fetchrow(query, *args)

    # Convenience methods
    async def delete(self, table: str, where: str, *args) -> str:
        query = f"DELETE FROM {table} WHERE {where};"
        return await self.execute(query, *args)

    async def insert(self,
                     table: str,
                     data: dict,
                     returning: str = "*"
                     ) -> asyncpg.Record | None:
        columns = list(data.keys())
        values = list(data.values())
        placeholders = ", ".join(f"${i+1}" for i in range(len(values)))
        col_names = ", ".join(columns)
        query = f"INSERT INTO {table} ({col_names}) VALUES ({placeholders})"
        if returning:
            query += f" RETURNING {returning}"
            return await self.fetchone(query, *values)
        await self.execute(query, *values)
        return None

    async def insert_on_conflict_do_nothing(self,
                     table: str,
                     data: dict,
                     ) -> str:
        """
        Returns the command tag, e.g. "INSERT 0 1" (inserted) or "INSERT 0 0" (conflict)
        """
        columns = list(data.keys())
        values = list(data.values())
        placeholders = ", ".join(f"${i+1}" for i in range(len(values)))
        col_names = ", ".join(columns)
        query = f"INSERT INTO {table} ({col_names}) VALUES ({placeholders})"
        query += " ON CONFLICT DO NOTHING"
        return await self.execute(query, *values)

    async def update(self,
                     table: str,
                     data: dict,
                     where: str,
                     where_args: tuple,
                     returning: str = "*"
                     ) -> asyncpg.Record | None:
        set_columns = list(data.keys())
        set_values = list(data.values())
        set_clause = ", ".join(f"{col} = ${i+1}" for i, col in enumerate(set_columns))
        offset = len(set_values)
        # renumber where placeholders to continue after set_values
        # (single pass, so $1 can't match the start of an already shifted $10)
        where_shifted = re.sub(r"\$(\d+)", lambda m: f"${int(m[1]) + offset}", where)
        query = f"UPDATE {table} SET {set_clause} WHERE {where_shifted}"
        if returning:
            query += f" RETURNING {returning}"
            return await self.fetchone(query, *set_values, *where_args)
        await self.execute(query, *set_values, *where_args)
        return None

    async def insert_many(self,
                          table: str,
                          columns: list[str],
                          rows: list[tuple],
                          ) -> None:
        """
        Bulk insert using COPY protocol, useful for data that is validated to
        not have conflicts, raises exception on error. table may be schema
        qualified (staging.gantt_projects)
        """
        if not rows:
            return
        schema_name, _, table_name = table.rpartition(".")
        async with self.pool.acquire() as conn:
            await conn.copy_records_to_table(
                    table_name,
                    schema_name=schema_name or None,
                    records=rows,
                    columns=columns,
                    )

    async def delete_many(self,
                          table: str,
                          where: str,
                          rows: list[tuple],
                          ) -> None:
        """
        Bulk delete using default protocol, raises exception on error
        """
        if not rows:
            return
        query = f"DELETE FROM {table} WHERE {where}"
        async with self.pool.acquire() as conn:
            async with conn.transaction():
                await conn.executemany(query, rows)

    async def update_many_raw(self,
                              query: str,
                              rows: list[tuple],
                              ) -> None:
        """
        Bulk update using the default protocol with a user supplied query string,
        raises an exception on error
        """
        if not rows:
            return
        async with self.pool.acquire() as conn:
            async with conn.transaction():
                await conn.executemany(query, rows)


    @asynccontextmanager
    async def transaction(self):
        """
        Perform multiple statements on the same transaction

        WARNING: db calls made through the standard methods do
                 not go through the transaction, only calls made through
                 the yielded connection are contained in the transaction
        """
        async with self.pool.acquire() as conn:
            async with conn.transaction():
                yield conn

class PG(_PGExecutor):
    """
    PostgreSQL connection manager and interface
    """
    def __init__(self):
        self._pool: asyncpg.Pool

        super().__init__(self)

    async def connect(self,
                      server: str,
                      port: int,
                      database: str,
                      username: str,
                      password: str,
                      max_size: int,
                      min_size: int,
                      **kwargs) -> None:
        """
        Establish a connection pool, failures propagate
        """
        self._pool = await asyncpg.create_pool(
                host=server,
                port=port,
                database=database,
                user=username,
                password=password,
                max_size=max_size,
                min_size=min_size,
                **kwargs)

    async def disconnect(self) -> None:
        """
        Terminate the connection pool
        """
        await self._pool.close()

pg = PG()
