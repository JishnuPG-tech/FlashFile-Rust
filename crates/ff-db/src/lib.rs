use bson::doc;
use chrono::{DateTime, Utc};
use ff_core::{FfError, Result};
use mongodb::{Client, Collection, Database as MongoDatabase};
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct UserRecord {
    #[serde(rename = "_id")]
    pub id: i64,
    pub join_date: DateTime<Utc>,
    pub is_banned: bool,
    pub token: Option<String>,
    pub token_expiry: Option<DateTime<Utc>>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct FileRecord {
    #[serde(rename = "_id")]
    pub hash: String,
    pub message_id: i32,
    pub file_name: String,
    pub file_size: u64,
    pub mime_type: String,
    pub owner_id: i64,
    pub created_at: DateTime<Utc>,
}

#[derive(Clone)]
pub struct Database {
    db: MongoDatabase,
}

impl Database {
    pub async fn connect(uri: &str, db_name: &str) -> Result<Self> {
        let client = Client::with_uri_str(uri)
            .await
            .map_err(|e| FfError::Database(e.to_string()))?;
        let db = client.database(db_name);
        db.run_command(doc! { "ping": 1 })
            .await
            .map_err(|e| FfError::Database(format!("MongoDB ping failed: {e}")))?;
        Ok(Self { db })
    }

    pub fn users(&self) -> Collection<UserRecord> {
        self.db.collection("users")
    }

    pub fn files(&self) -> Collection<FileRecord> {
        self.db.collection("files")
    }

    pub async fn upsert_user(&self, user_id: i64) -> Result<()> {
        let filter = doc! { "_id": user_id };
        if self
            .users()
            .find_one(filter.clone())
            .await
            .map_err(|e| FfError::Database(e.to_string()))?
            .is_none()
        {
            let record = UserRecord {
                id: user_id,
                join_date: Utc::now(),
                is_banned: false,
                token: None,
                token_expiry: None,
            };
            self.users()
                .insert_one(record)
                .await
                .map_err(|e| FfError::Database(e.to_string()))?;
        }
        Ok(())
    }

    pub async fn save_file(&self, file: FileRecord) -> Result<()> {
        self.files()
            .insert_one(file)
            .await
            .map_err(|e| FfError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn get_file(&self, hash: &str) -> Result<Option<FileRecord>> {
        self.files()
            .find_one(doc! { "_id": hash })
            .await
            .map_err(|e| FfError::Database(e.to_string()))
    }
}
