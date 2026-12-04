from django.db import models


class User(models.Model):
    email = models.EmailField(unique=True)
    nick = models.CharField(max_length=50, db_column="nick")
    created_at = models.DateTimeField(auto_now_add=True)

    class Meta:
        db_table = "users"


class Order(models.Model):
    user = models.ForeignKey(User, on_delete=models.CASCADE)
    total = models.DecimalField(max_digits=10, decimal_places=2)
    status = models.CharField(max_length=20)

    class Meta:
        db_table = "orders"
