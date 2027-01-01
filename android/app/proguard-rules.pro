# WorkManager's database (Room) made by reflection: its constructor kept, else the app fails as it starts
-keep class * extends androidx.room.RoomDatabase { <init>(); }
-keep class androidx.work.impl.WorkDatabase_Impl { *; }
