from sqlalchemy import select, update

from .models import OrderItem, User


def by_email(session, email):
    return session.scalars(select(User).where(User.email == email)).first()


def rename(session, user_id, nick):
    session.execute(update(User).where(User.id == user_id).values(nickname=nick))


def add_item(session):
    session.add(OrderItem(order_id=1, sku="A", qty=2))
