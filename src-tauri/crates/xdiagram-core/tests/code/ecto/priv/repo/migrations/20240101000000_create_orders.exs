defmodule Shop.Repo.Migrations.CreateOrders do
  use Ecto.Migration

  def change do
    create table(:orders) do
      add :user_id, references(:users)
      add :total, :decimal
      add :status, :string
    end

    create index(:orders, [:status])

    alter table(:users) do
      add :nick, :string
    end
  end
end
