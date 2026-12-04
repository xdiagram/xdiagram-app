from .models import Order, User


def recent(email):
    return Order.objects.filter(user__email=email, status="paid").order_by("-total")


def rename(user_id, nick):
    User.objects.filter(pk=user_id).update(nick=nick)


def signup(email):
    return User.objects.get_or_create(email=email)
