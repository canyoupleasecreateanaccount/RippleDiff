def f__shop_api_checkout(price: float, discount: float) -> float:
    return t__("return|shop.api.checkout|6|11|", t__("call|shop.api.checkout|6|11|shop.orders.create_order", f__shop_orders_create_order(price, discount)) + t__("call|shop.api.checkout|6|43|shop.external.get_fee", x__shop_external_get_fee()))

def f__shop_audit_audit_discount(price: float, discount: float) -> str:
    t__("call|shop.audit.audit_discount|5|4|shop.pricing.calculate_discount", f__shop_pricing_calculate_discount(price, discount))
    return t__("return|shop.audit.audit_discount|6|11|", 'logged')

def f__shop_external_get_fee() -> float:
    raise t__("call|shop.external.get_fee|2|10|<builtin>.NotImplementedError", NotImplementedError('External integration: scenario stub required'))

def f__shop_orders_calculate_total(price: float, discount: float) -> float:
    amount = t__("assign|shop.orders.calculate_total|5|13|amount", t__("call|shop.orders.calculate_total|5|13|shop.pricing.calculate_discount", f__shop_pricing_calculate_discount(price, discount)))
    return t__("return|shop.orders.calculate_total|6|11|", price - amount)

def f__shop_orders_create_order(price: float, discount: float) -> float:
    total = t__("assign|shop.orders.create_order|10|12|total", t__("call|shop.orders.create_order|10|12|shop.orders.calculate_total", f__shop_orders_calculate_total(price, discount)))
    if t__("cond|shop.orders.create_order|11|7|if", total > 75):
        shipping = t__("assign|shop.orders.create_order|12|19|shipping", 0)
    else:
        shipping = t__("assign|shop.orders.create_order|14|19|shipping", 10)
    return t__("return|shop.orders.create_order|15|11|", total + shipping)

def f__shop_other_calculate_discount(price: float, discount: float) -> float:
    return t__("return|shop.other.calculate_discount|2|11|", price + discount)

def f__shop_other_unrelated(price: float, discount: float) -> float:
    return t__("return|shop.other.unrelated|6|11|", t__("call|shop.other.unrelated|6|11|shop.other.calculate_discount", f__shop_other_calculate_discount(price, discount)))

def f__shop_pricing_calculate_discount(price: float, discount: float) -> float:
    return t__("return|shop.pricing.calculate_discount|2|11|", price * t__("call|shop.pricing.calculate_discount|2|19|<builtin>.min", min(discount, 0.2)))

f__shop_api_checkout(a0, a1)
