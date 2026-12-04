defmodule Shop.Accounts.User do
  use Ecto.Schema
  import Ecto.Changeset

  schema "users" do
    field :email, :string
    field :nick, :string
    field :created_at, :utc_datetime
    has_many :orders, Shop.Orders.Order
  end

  def changeset(user, attrs) do
    user
    |> cast(attrs, [:email, :nick])
    |> validate_required([:email])
  end
end
