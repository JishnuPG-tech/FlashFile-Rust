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
    pub file_unique_id: String,
    pub public_hash: String,
    pub canonical_message_id: i32,
    pub message_id: i32,
    pub file_name: String,
    pub file_size: u64,
    pub mime_type: String,
    pub owner_id: i64,
    pub created_at: DateTime<Utc>,
}

use dashmap::DashMap;
use std::sync::Arc;

#[derive(Clone)]
pub struct Database {
    db: MongoDatabase,
    file_cache: Arc<DashMap<String, FileRecord>>,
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
        Ok(Self {
            db,
            file_cache: Arc::new(DashMap::new()),
        })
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
        if self.file_cache.len() > 1000 {
            self.file_cache.clear();
        }
        self.file_cache.insert(file.hash.clone(), file.clone());
        self.files()
            .insert_one(file)
            .await
            .map_err(|e| FfError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn get_file(&self, hash: &str) -> Result<Option<FileRecord>> {
        if let Some(cached) = self.file_cache.get(hash) {
            return Ok(Some(cached.clone()));
        }
        let found = self
            .files()
            .find_one(doc! { "_id": hash })
            .await
            .map_err(|e| FfError::Database(e.to_string()))?;
        if let Some(ref f) = found {
            if self.file_cache.len() > 1000 {
                self.file_cache.clear();
            }
            self.file_cache.insert(hash.to_string(), f.clone());
        }
        Ok(found)
    }

    pub async fn set_banned(&self, user_id: i64, banned: bool) -> Result<()> {
        self.users()
            .update_one(
                doc! { "_id": user_id },
                doc! { "$set": { "is_banned": banned } },
            )
            .await
            .map_err(|e| FfError::Database(e.to_string()))?;
        Ok(())
    }

    pub async fn is_banned(&self, user_id: i64) -> Result<bool> {
        let user = self
            .users()
            .find_one(doc! { "_id": user_id })
            .await
            .map_err(|e| FfError::Database(e.to_string()))?;
        Ok(user.map(|u| u.is_banned).unwrap_or(false))
    }

    pub async fn count_users(&self) -> Result<u64> {
        self.users()
            .count_documents(doc! {})
            .await
            .map_err(|e| FfError::Database(e.to_string()))
    }

    pub async fn count_files(&self) -> Result<u64> {
        self.files()
            .count_documents(doc! {})
            .await
            .map_err(|e| FfError::Database(e.to_string()))
    }

    pub async fn list_user_ids(&self) -> Result<Vec<i64>> {
        use futures::TryStreamExt;
        let mut cursor = self
            .users()
            .find(doc! {})
            .await
            .map_err(|e| FfError::Database(e.to_string()))?;
        let mut ids = Vec::new();
        while let Some(u) = cursor
            .try_next()
            .await
            .map_err(|e| FfError::Database(e.to_string()))?
        {
            ids.push(u.id);
        }
        Ok(ids)
    }

    pub async fn set_authorized(&self, user_id: i64, authorized: bool) -> Result<()> {
        let col: Collection<bson::Document> = self.db.collection("authorized_users");
        if authorized {
            let _ = col
                .update_one(
                    doc! { "user_id": user_id },
                    doc! { "$set": { "user_id": user_id } },
                )
                .upsert(true)
                .await;
        } else {
            let _ = col.delete_one(doc! { "user_id": user_id }).await;
        }
        Ok(())
    }

    pub async fn list_authorized(&self) -> Result<Vec<i64>> {
        use futures::TryStreamExt;
        let col: Collection<bson::Document> = self.db.collection("authorized_users");
        let mut cursor = col
            .find(doc! {})
            .await
            .map_err(|e| FfError::Database(e.to_string()))?;
        let mut ids = Vec::new();
        while let Ok(Some(d)) = cursor.try_next().await {
            if let Ok(uid) = d.get_i64("user_id") {
                ids.push(uid);
            }
        }
        Ok(ids)
    }
}
