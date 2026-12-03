import sqlite3, json, collections
c = sqlite3.connect('file:C:/Users/17124/.gongga/gongga.db?mode=ro', uri=True)
print('event kinds:', c.execute("select kind, count(*) from events group by 1 order by 2 desc limit 25").fetchall())
