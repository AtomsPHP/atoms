use atoms_laravel::{Client, Error};

pub struct Counter<'a> {
    client: &'a Client,
    atom_type: &'a str,
    id: &'a str,
}

impl<'a> Counter<'a> {
    pub fn new(client: &'a Client, atom_type: &'a str, id: &'a str) -> Self {
        Self {
            client,
            atom_type,
            id,
        }
    }

    pub async fn increment(&self, by: i64) -> Result<i64, Error> {
        self.client
            .call(self.atom_type, self.id, "increment", [by])
            .await
    }

    pub async fn get_value(&self) -> Result<i64, Error> {
        self.client
            .call(self.atom_type, self.id, "getValue", [] as [i64; 0])
            .await
    }
}
