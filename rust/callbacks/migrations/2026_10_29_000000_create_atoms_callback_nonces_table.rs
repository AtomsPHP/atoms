use laravel::db::AnyTransaction;

pub async fn migrate(tx: &mut AnyTransaction<'_>) -> laravel::Result<()> {
    tx.query("CREATE TABLE atoms_callback_nonces (nonce_hash CHAR(64) PRIMARY KEY, expires_at BIGINT NOT NULL)")
        .statement().await?;
    tx.query("CREATE INDEX atoms_callback_nonces_expiry ON atoms_callback_nonces (expires_at)")
        .statement().await?;
    Ok(())
}
