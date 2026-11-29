class Cart:
    def total(self):
        return self.subtotal() + 1

    def subtotal(self):
        return 10


class Invoice:
    def total(self):
        return 0


def use_cart():
    cart = Cart()
    return cart.total()


def use_param(obj):
    return obj.total()
